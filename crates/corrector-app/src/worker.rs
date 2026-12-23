use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use corrector_core::{Proposal, Session};

use crate::Result;
use crate::platform::{Bounds, FieldReader, Focus, Remote};
use crate::proofreader::Proofreader;

/// How long typing must stop before it is reviewed.
const PAUSE: Duration = Duration::from_millis(700);

/// How much of the field to read, in UTF-16 units.
const MAX_READ: usize = 3000;

/// What the field holds before the caret, and whether that is all.
pub struct FieldText {
    pub text: String,
    pub is_all: bool,
}

/// Does everything that may block, on its own thread, so that the hook thread never waits for another app.
#[derive(Clone)]
pub struct Worker {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    jobs: Mutex<Jobs>,
    changed: Condvar,
}

/// Only the newest request of each kind matters.
#[derive(Default)]
struct Jobs {
    review: Option<(Box<Session>, Focus, Proofreader)>,
    place: Option<(Proposal, Focus)>,
    confirm: Option<(Proposal, Focus)>,
    check: Option<(Instant, u32)>,
    pause_ends: Option<(Instant, Focus)>,
}

enum Job {
    Review(Box<Session>, Focus, Proofreader),
    Place(Proposal, Focus),
    Confirm(Proposal, Focus),
    Check(u32),
    Pause(Focus),
}

impl Worker {
    /// Answers through `Engine::on_checked`, `on_pause`, `on_reviewed` and `on_confirmed`, and gives sessions back through `returned`.
    pub fn start(remote: Remote, returned: Sender<Box<Session>>) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = Self { shared: shared.clone() };
        std::thread::spawn(move || run(&shared, &remote, &returned));
        worker
    }

    /// `ticket` comes back with the answer.
    pub fn check(&self, ticket: u32, delay: Duration) {
        self.shared.lock().check = Some((Instant::now() + delay, ticket));
        self.shared.changed.notify_one();
    }

    pub fn restart_pause(&self, focus: Focus) {
        let ends = (Instant::now() + PAUSE, focus);
        // If a pause was already running, the thread wakes up when that one ends and sees the later time.
        if self.shared.lock().pause_ends.replace(ends).is_none() {
            self.shared.changed.notify_one();
        }
    }

    /// Finds the clear fixes, gives the session back and leaves the rest to the proofreader.
    pub fn review(&self, session: Box<Session>, focus: Focus, proofreader: Proofreader) {
        self.shared.lock().review = Some((session, focus, proofreader));
        self.shared.changed.notify_one();
    }

    /// Finds out where to show a proposal, if it still fits.
    pub fn place(&self, proposal: Proposal, focus: Focus) {
        self.shared.lock().place = Some((proposal, focus));
        self.shared.changed.notify_one();
    }

    /// Checks that a proposal still fits the text in the field.
    pub fn confirm(&self, proposal: Proposal, focus: Focus) {
        self.shared.lock().confirm = Some((proposal, focus));
        self.shared.changed.notify_one();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn next(&self) -> Job {
        let mut jobs = self.lock();
        loop {
            if let Some((session, focus, proofreader)) = jobs.review.take() {
                return Job::Review(session, focus, proofreader);
            }
            if let Some((proposal, focus)) = jobs.place.take() {
                return Job::Place(proposal, focus);
            }
            if let Some((proposal, focus)) = jobs.confirm.take() {
                return Job::Confirm(proposal, focus);
            }
            let now = Instant::now();
            if let Some((_, ticket)) = jobs.check.take_if(|(at, _)| *at <= now) {
                return Job::Check(ticket);
            }
            if let Some((_, focus)) = jobs.pause_ends.take_if(|(at, _)| *at <= now) {
                return Job::Pause(focus);
            }

            let next = jobs.check.map(|(at, _)| at).into_iter().chain(jobs.pause_ends.map(|(at, _)| at)).min();
            jobs = match next {
                Some(at) => {
                    let waited = self.changed.wait_timeout(jobs, at - now);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => self.changed.wait(jobs).unwrap_or_else(PoisonError::into_inner),
            };
        }
    }
}

fn run(shared: &Shared, remote: &Remote, returned: &Sender<Box<Session>>) {
    let mut reader = None;
    loop {
        match shared.next() {
            Job::Check(ticket) => {
                let focus = Focus::current();
                let is_correctable =
                    with_reader(&mut reader, |reader| Ok(reader.is_correctable(focus)? && Focus::current() == focus));
                remote.post(move |engine| engine.on_checked(ticket, focus, is_correctable));
            }
            Job::Pause(focus) => {
                let mut before = None;
                with_reader(&mut reader, |reader| {
                    if Focus::current() == focus && reader.is_correctable(focus)? {
                        before = reader.text_before_caret(MAX_READ)?;
                    }
                    Ok(true)
                });
                let before = before.map(|text| FieldText { is_all: text.encode_utf16().count() < MAX_READ, text });
                remote.post(move |engine| engine.on_pause(focus, before));
            }
            Job::Review(mut session, focus, proofreader) => {
                let found = catch_unwind(AssertUnwindSafe(|| (session.review(), session.draft())));
                if returned.send(session).is_err() {
                    return;
                }
                if let Ok((proposal, draft)) = found {
                    proofreader.ask(draft, proposal, focus);
                }
            }
            Job::Place(proposal, focus) => {
                let mut caret: Option<Bounds> = None;
                let is_in_place = with_reader(&mut reader, |reader| {
                    let is_in_place = is_in_place(reader, &proposal, focus)?;
                    if is_in_place {
                        caret = reader.caret_bounds(focus);
                    }
                    Ok(is_in_place)
                });
                if is_in_place && let Some(caret) = caret {
                    remote.post(move |engine| engine.on_reviewed(proposal, focus, caret));
                }
            }
            Job::Confirm(proposal, focus) => {
                if with_reader(&mut reader, |reader| is_in_place(reader, &proposal, focus)) {
                    remote.post(move |engine| engine.on_confirmed(proposal, focus));
                }
            }
        }
    }
}

/// Runs `question`, creating the reader if there is none yet. Failure means no.
fn with_reader(reader: &mut Option<FieldReader>, question: impl FnOnce(&FieldReader) -> Result<bool>) -> bool {
    let answer = match reader {
        Some(reader) => question(reader),
        None => FieldReader::new().and_then(|new| question(reader.insert(new))),
    };
    answer.unwrap_or_else(|error| {
        eprintln!("Cannot check the field: {error}");
        false
    })
}

/// True if the text to fix is right before the caret, as far as the field can tell.
fn is_in_place(reader: &FieldReader, proposal: &Proposal, focus: Focus) -> Result<bool> {
    let expected = &proposal.expected_before_caret;
    if Focus::current() != focus || !reader.is_correctable(focus)? {
        return Ok(false);
    }
    let found = reader.text_before_caret(expected.encode_utf16().count())?;
    Ok(Focus::current() == focus && found.is_none_or(|found| ends_with(&found, expected)))
}

/// Web editors turn some spaces into no-break spaces.
fn ends_with(text: &str, end: &str) -> bool {
    text.replace('\u{A0}', " ").ends_with(&end.replace('\u{A0}', " "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_break_spaces_count_as_spaces() {
        assert!(ends_with("see teh\u{A0}cat ", "teh cat\u{A0}"));
        assert!(!ends_with("see the cat ", "teh cat "));
        assert!(!ends_with("", "teh"));
    }
}
