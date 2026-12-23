use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use corrector_core::{Edit, Key, Proposal, Session};

/// Longest a key waits for a review to finish. Windows drops hooks that answer too slowly.
const MAX_WAIT: Duration = Duration::from_millis(50);

type Change = Box<dyn FnOnce(&mut Session)>;

/// The typing session, and whether the caret is inside a word that must be left alone.
pub struct Typing {
    /// `None` while the worker reviews it.
    session: Option<Box<Session>>,
    returned: Receiver<Box<Session>>,
    /// To be made as soon as the session is back.
    changes: Vec<Change>,
    ignored: HashSet<String>,
    is_inside_word: bool,
    skip_rest_of_word: bool,
}

impl Typing {
    /// `returned` hands back sessions taken with `lend`.
    pub fn new(session: Session, returned: Receiver<Box<Session>>) -> Self {
        Self {
            session: Some(Box::new(session)),
            returned,
            changes: Vec::new(),
            ignored: HashSet::new(),
            is_inside_word: false,
            skip_rest_of_word: false,
        }
    }

    fn session(&mut self, wait: Duration) -> Option<&mut Session> {
        if self.session.is_none() {
            let mut session = self.returned.recv_timeout(wait).ok()?;
            for change in self.changes.drain(..) {
                change(&mut session);
            }
            self.session = Some(session);
        }
        self.session.as_deref_mut()
    }

    fn change(&mut self, change: impl FnOnce(&mut Session) + 'static) {
        match self.session(Duration::ZERO) {
            Some(session) => change(session),
            None => self.changes.push(Box::new(change)),
        }
    }

    pub fn is_inside_word(&self) -> bool {
        self.is_inside_word
    }

    /// The caret may still be in the same half-typed word, whose tail alone would look like a typo.
    pub fn forget(&mut self) {
        self.change(|session| {
            session.on_key(Key::CaretMoved);
        });
        self.skip_rest_of_word |= self.is_inside_word;
    }

    /// The caret has left the word it was in.
    pub fn leave_word(&mut self) {
        self.is_inside_word = false;
        self.skip_rest_of_word = false;
    }

    /// Something unknown went into the field, so the rest of the word cannot be judged.
    pub fn lose_word(&mut self) {
        self.is_inside_word = true;
        self.forget();
    }

    pub fn on_key(&mut self, key: Key, is_allowed: bool) -> Option<Edit> {
        let ends_word = matches!(key, Key::Enter | Key::Char(' ' | '\u{A0}'));
        if key != Key::Backspace {
            self.is_inside_word = is_part_of_word(key);
        }
        if !is_allowed {
            self.skip_rest_of_word = !ends_word && key != Key::CaretMoved;
            return None;
        }
        if self.skip_rest_of_word && !ends_word && key != Key::CaretMoved {
            return None;
        }
        self.skip_rest_of_word = false;

        // With changes waiting, an earlier key has already given up on this word.
        let wait = if self.changes.is_empty() { MAX_WAIT } else { Duration::ZERO };
        match self.session(wait) {
            Some(session) => session.on_key(key),
            None => {
                self.forget();
                None
            }
        }
    }

    pub fn take_undone(&mut self) -> Option<String> {
        self.session.as_mut()?.take_undone()
    }

    pub fn lend(&mut self) -> Option<Box<Session>> {
        self.session(Duration::ZERO)?;
        self.session.take()
    }

    pub fn is_current(&mut self, proposal: &Proposal) -> bool {
        self.session(Duration::ZERO).is_some_and(|session| session.is_current(proposal))
    }

    pub fn accept(&mut self, proposal: Proposal) -> Option<Edit> {
        self.session(Duration::ZERO)?.accept(proposal)
    }

    pub fn set_ignored(&mut self, words: &[String]) {
        let wanted: HashSet<String> = words.iter().map(|word| word.to_lowercase()).collect();
        let before = std::mem::replace(&mut self.ignored, wanted.clone());
        self.change(move |session| {
            for word in before.difference(&wanted) {
                session.stop_ignoring(word);
            }
            for word in wanted.difference(&before) {
                session.ignore(word);
            }
        });
    }
}

pub fn is_part_of_word(key: Key) -> bool {
    matches!(key, Key::Char(character) if !matches!(character, ' ' | '\u{A0}'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_text(typing: &mut Typing, text: &str, is_allowed: bool) -> Option<Edit> {
        text.chars().filter_map(|character| typing.on_key(Key::Char(character), is_allowed)).last()
    }

    #[test]
    fn a_key_that_types_nothing_does_not_spoil_the_word_after_it() {
        let mut typing = Typing::new(Session::new(), std::sync::mpsc::channel().1);
        assert_eq!(type_text(&mut typing, "wrod ", false), None);
        typing.on_key(Key::CaretMoved, false);
        assert!(type_text(&mut typing, "becuase ", true).is_some());
    }

    #[test]
    fn a_word_begun_where_typing_is_not_allowed_is_left_alone() {
        let mut typing = Typing::new(Session::new(), std::sync::mpsc::channel().1);
        type_text(&mut typing, "x", false);
        assert_eq!(type_text(&mut typing, "becuase ", true), None);
        assert!(type_text(&mut typing, "becuase ", true).is_some());
    }
}
