use std::rc::Rc;
use std::sync::mpsc;

use corrector_core::{Edit, Key, Proposal, Session};

use crate::Result;
use crate::guard::Guard;
use crate::hotkey::Hotkey;
use crate::platform::{self, App, Bounds, Focus, Hint, HintContent, Hook, KeyPress, Remote, Typed};
use crate::preview::shorten;
use crate::proofreader::{Checker, Proofreader, Status};
use crate::settings::Settings;
use crate::typing::{Typing, is_part_of_word};
use crate::worker::{FieldText, Worker};

/// What the tray needs to know.
pub enum Notice {
    /// The user is now in this app. Never sent for the taskbar and the like.
    AppChanged(App),
    /// The user took back the correction of this word.
    Undone(String),
    Failed(String),
    /// Whether the model in Ollama can be used.
    Ollama(Status),
}

/// Connects the hook, the guard, the worker and the typing session. Lives on the hook thread.
pub struct Engine {
    typing: Typing,
    guard: Guard,
    worker: Worker,
    proofreader: Proofreader,
    notify: Rc<dyn Fn(Notice)>,
    /// `None` while paused.
    hook: Option<Hook>,
    is_paused: bool,
    review_on_pause: bool,

    hint: Hint,
    /// What the hint offers. Anything the user does but press the hotkey takes it away.
    suggestion: Option<(Proposal, Focus)>,
    hotkey: Hotkey,
    /// Its repeats must not reach the app either.
    is_hotkey_down: bool,
}

impl Engine {
    /// `only_process` limits it to one app and overrides the excluded apps.
    pub fn new(
        remote: Remote,
        settings: &Settings,
        only_process: Option<u32>,
        notify: impl Fn(Notice) + 'static,
    ) -> Result<Self> {
        let notify: Rc<dyn Fn(Notice)> = Rc::new(notify);
        let mut session = Session::new();
        warm_up(&mut session);
        let (give_back, returned) = mpsc::channel();
        let worker = Worker::start(remote.clone(), give_back);
        let proofreader = Proofreader::start(worker.clone(), move |status| {
            remote.post(move |engine| (engine.notify)(Notice::Ollama(status)));
        });
        let mut engine = Self {
            typing: Typing::new(session, returned),
            guard: Guard::new(worker.clone(), only_process, notify.clone()),
            worker,
            proofreader,
            notify,
            hook: None,
            is_paused: false,
            review_on_pause: false,
            hint: Hint::start()?,
            suggestion: None,
            hotkey: settings.fix_hotkey,
            is_hotkey_down: false,
        };
        engine.apply(settings);
        engine.hook = Some(Hook::install()?);
        Ok(engine)
    }

    pub fn apply(&mut self, settings: &Settings) {
        self.dismiss();
        self.review_on_pause = settings.review_on_pause;
        self.hotkey = settings.fix_hotkey;
        self.proofreader.set_checker(match &settings.ollama_model {
            _ if !settings.check_grammar || !settings.review_on_pause => Checker::None,
            None => Checker::BuiltIn,
            Some(model) => Checker::Ollama(model.clone()),
        });
        self.typing.set_ignored(&settings.ignored_words);
        self.guard.set_excluded_apps(&settings.excluded_apps, &mut self.typing);
    }

    pub fn set_paused(&mut self, is_paused: bool) {
        self.dismiss();
        self.is_paused = is_paused;
        self.typing.forget();
        self.hook = None;
        self.reinstall();
    }

    /// The system may have dropped the hook while asleep or locked.
    pub fn on_wake(&mut self) {
        self.reinstall();
    }

    fn reinstall(&mut self) {
        if self.is_paused {
            return;
        }
        self.hook = None;
        match Hook::install() {
            Ok(hook) => self.hook = Some(hook),
            Err(error) => (self.notify)(Notice::Failed(format!("Cannot watch the keyboard. {error}"))),
        }
        self.guard.focus_may_move(&mut self.typing);
    }

    fn dismiss(&mut self) {
        self.proofreader.cancel();
        if self.suggestion.take().is_some() {
            self.hint.hide();
        }
    }

    /// The text may have moved away from the hint.
    pub fn on_scroll(&mut self) {
        self.dismiss();
    }

    pub fn on_focus_changed(&mut self) {
        self.dismiss();
        self.guard.on_focus_changed(&mut self.typing);
    }

    /// A click, or anything else after which the caret may be somewhere else.
    pub fn on_caret_left(&mut self) {
        self.dismiss();
        self.typing.leave_word();
        self.guard.focus_may_move(&mut self.typing);
    }

    pub fn on_checked(&mut self, ticket: u32, focus: Focus, is_correctable: bool) {
        self.guard.on_checked(ticket, focus, is_correctable, &mut self.typing);
    }

    /// Returns true when the key was replaced by an edit and must not reach the app.
    pub fn on_key(&mut self, press: KeyPress, typed: Typed) -> bool {
        if self.is_hotkey_down && press.is_key(self.hotkey.key) {
            return true;
        }
        self.proofreader.cancel();
        if let Some((proposal, focus)) = self.suggestion.take() {
            self.hint.hide();
            if press.is_hotkey(self.hotkey) {
                self.is_hotkey_down = true;
                self.worker.confirm(proposal, focus);
                return true;
            }
        }

        let is_allowed = self.guard.allows_typing(&mut self.typing);
        let (key, can_replace) = match typed {
            Typed::DeadKey => return false,
            Typed::MayMoveFocus => {
                self.on_caret_left();
                return false;
            }
            Typed::Unknown => {
                self.typing.lose_word();
                return false;
            }
            Typed::Key(key) => (key, true),
            Typed::AfterDeadKey(character, key) => {
                if self.track(Key::Char(character), is_allowed).is_some() {
                    self.typing.forget();
                }
                // The dead key is still waiting in the app and would mix with our backspaces.
                (key, false)
            }
        };

        let edit = self.track(key, is_allowed);
        if let Some(word) = self.typing.take_undone() {
            (self.notify)(Notice::Undone(word));
        }
        let Some(edit) = edit else { return false };
        // Held Ctrl or Alt would turn our backspaces into shortcuts.
        if can_replace
            && self.guard.allows_edit(&mut self.typing)
            && !platform::is_chord_held()
            && platform::send(&edit, Some(press))
        {
            return true;
        }
        self.typing.forget();
        false
    }

    pub fn on_key_up(&mut self, press: KeyPress) {
        if press.is_key(self.hotkey.key) {
            self.is_hotkey_down = false;
        }
    }

    fn track(&mut self, key: Key, is_allowed: bool) -> Option<Edit> {
        if is_part_of_word(key) && !self.typing.is_inside_word() {
            self.guard.recheck();
        }
        if is_allowed && self.review_on_pause {
            self.worker.restart_pause(self.guard.focus());
        }
        self.typing.on_key(key, is_allowed)
    }

    pub fn on_pause(&mut self, focus: Focus, field: Option<FieldText>) {
        // While a check is running the worker is busy, and a borrowed session would hold up the next key.
        if self.allows_suggestions()
            && !self.guard.is_checking()
            && self.guard.focus() == focus
            && let Some(mut session) = self.typing.lend()
        {
            if let Some(FieldText { text, is_all }) = field {
                session.extend_back(&text, is_all);
            }
            self.worker.review(session, focus, self.proofreader.clone());
        }
    }

    pub fn on_reviewed(&mut self, proposal: Proposal, focus: Focus, caret: Bounds) {
        if !self.allows_suggestions() || self.guard.focus() != focus || !self.typing.is_current(&proposal) {
            return;
        }
        let preview = shorten(proposal.preview.clone());
        self.hint.show(HintContent { hotkey: self.hotkey.to_string(), preview, caret });
        self.suggestion = Some((proposal, focus));
    }

    pub fn on_confirmed(&mut self, proposal: Proposal, focus: Focus) {
        if !self.guard.allows_edit(&mut self.typing) || self.guard.focus() != focus {
            return;
        }
        let Some(edit) = self.typing.accept(proposal) else { return };
        if platform::send(&edit, None) {
            // It may have been the quick fixes, with the grammar still to come.
            self.worker.restart_pause(focus);
        } else {
            self.typing.forget();
        }
    }

    fn allows_suggestions(&mut self) -> bool {
        self.review_on_pause
            && !self.is_paused
            && self.guard.allows_edit(&mut self.typing)
            && !platform::is_anything_held()
    }
}

/// Loads everything the first key would need. Windows drops hooks that answer too slowly.
fn warm_up(session: &mut Session) {
    for character in "teh wramup ".chars() {
        session.on_key(Key::Char(character));
    }
    session.review();
    session.on_key(Key::CaretMoved);
}
