use std::collections::HashSet;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::engine::Notice;
use crate::platform::{App, Focus};
use crate::typing::Typing;
use crate::worker::Worker;

/// How long an app gets to move its focus after a click, Tab or shortcut before it is checked.
const SETTLE: Duration = Duration::from_millis(50);

/// Longest a routine recheck may take before its silence counts as a refusal. Nobody types a word faster.
const MAX_RECHECK: Duration = Duration::from_millis(150);

/// Browsers describe their fields only after the first request, so an early refusal may be premature.
const RETRY: Duration = Duration::from_millis(300);
const MAX_RETRIES: u32 = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Unresolved,
    Refused,
    Allowed,
}

/// Decides whether the focused field may be corrected. Anything not known to be safe is refused.
/// Methods that take `Typing` make it forget everything when the field is no longer the same or no longer safe.
pub struct Guard {
    worker: Worker,
    only_process: Option<u32>,
    notify: Rc<dyn Fn(Notice)>,
    excluded_apps: HashSet<String>,
    last_app: Option<App>,

    focus: Focus,
    verdict: Verdict,
    is_app_allowed: bool,
    ticket: u32,
    retries_left: u32,
    checking_since: Option<Instant>,
}

impl Guard {
    /// Refuses everything until `set_excluded_apps` is called.
    pub fn new(worker: Worker, only_process: Option<u32>, notify: Rc<dyn Fn(Notice)>) -> Self {
        Self {
            worker,
            only_process,
            notify,
            excluded_apps: HashSet::new(),
            last_app: None,
            focus: Focus::current(),
            verdict: Verdict::Refused,
            is_app_allowed: false,
            ticket: 0,
            retries_left: 0,
            checking_since: None,
        }
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn set_excluded_apps(&mut self, names: &[String], typing: &mut Typing) {
        self.excluded_apps = names.iter().map(|name| name.to_lowercase()).collect();
        self.invalidate(Duration::ZERO, typing);
    }

    /// True if characters typed now may be tracked.
    pub fn allows_typing(&mut self, typing: &mut Typing) -> bool {
        if Focus::current() != self.focus {
            self.invalidate(Duration::ZERO, typing);
        }
        self.verdict == Verdict::Allowed
    }

    /// Stricter than `allows_typing`: also refuses while the app is slow to confirm the last check.
    pub fn allows_edit(&mut self, typing: &mut Typing) -> bool {
        self.allows_typing(typing) && self.checking_since.is_none_or(|since| since.elapsed() <= MAX_RECHECK)
    }

    pub fn is_checking(&self) -> bool {
        self.checking_since.is_some()
    }

    /// Checks again without interrupting, for focus changes that no event announced.
    pub fn recheck(&mut self) {
        if self.is_app_allowed && self.checking_since.is_none() {
            self.start_check(Duration::ZERO);
        }
    }

    pub fn on_focus_changed(&mut self, typing: &mut Typing) {
        self.invalidate(Duration::ZERO, typing);
    }

    pub fn focus_may_move(&mut self, typing: &mut Typing) {
        self.invalidate(SETTLE, typing);
    }

    fn invalidate(&mut self, delay: Duration, typing: &mut Typing) {
        self.focus = Focus::current();
        self.verdict = Verdict::Unresolved;
        typing.forget();

        self.is_app_allowed = self.allows_app();
        if self.is_app_allowed {
            self.retries_left = MAX_RETRIES;
            self.start_check(delay);
        } else {
            self.verdict = Verdict::Refused;
            self.checking_since = None;
            self.ticket += 1;
        }
    }

    fn start_check(&mut self, delay: Duration) {
        self.checking_since = Some(Instant::now());
        self.request_check(delay);
    }

    fn request_check(&mut self, delay: Duration) {
        self.ticket += 1;
        self.worker.check(self.ticket, delay);
    }

    pub fn on_checked(&mut self, ticket: u32, focus: Focus, is_correctable: bool, typing: &mut Typing) {
        if ticket != self.ticket {
            return;
        }
        if focus != self.focus {
            self.invalidate(Duration::ZERO, typing);
            return;
        }

        self.checking_since = None;
        if is_correctable {
            self.verdict = Verdict::Allowed;
            return;
        }
        if self.verdict == Verdict::Allowed {
            typing.forget();
        }
        self.verdict = Verdict::Refused;
        if self.retries_left > 0 {
            self.retries_left -= 1;
            self.request_check(RETRY);
        }
    }

    fn allows_app(&mut self) -> bool {
        if let Some(only) = self.only_process {
            return self.focus.process_id() == only;
        }
        let Some(app) = self.focus.app() else {
            return false;
        };
        let is_allowed = !self.excluded_apps.contains(&app.name.to_lowercase());
        if !app.is_shell && self.last_app.as_ref() != Some(&app) {
            (self.notify)(Notice::AppChanged(app.clone()));
            self.last_app = Some(app);
        }
        is_allowed
    }
}
