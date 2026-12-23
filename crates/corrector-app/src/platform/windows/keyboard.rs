use std::cell::Cell;

use corrector_core::{Edit, Key};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_EXTENDED};

use crate::hotkey::{Hotkey, HotkeyKey};
use crate::platform::Typed;

/// Marks our own events so that the hook ignores them.
pub const TAG: usize = 0xC0AAEC7;

const BACKSPACE_SCAN_CODE: u16 = 0x0E;

/// Makes ToUnicodeEx look at the dead key that is waiting, which all apps share, without using it up.
const KEEP_DEAD_KEY: u32 = 4;

#[derive(Clone, Copy)]
pub struct KeyPress {
    virtual_key: VIRTUAL_KEY,
    scan_code: u16,
    is_extended: bool,
    is_alt_down: bool,
}

impl From<&KBDLLHOOKSTRUCT> for KeyPress {
    fn from(key: &KBDLLHOOKSTRUCT) -> Self {
        Self {
            virtual_key: VIRTUAL_KEY(key.vkCode as u16),
            scan_code: key.scanCode as u16,
            is_extended: key.flags.contains(LLKHF_EXTENDED),
            is_alt_down: key.flags.contains(LLKHF_ALTDOWN),
        }
    }
}

impl KeyPress {
    pub fn is_key(self, key: HotkeyKey) -> bool {
        self.virtual_key.0
            == match key {
                HotkeyKey::Space => VK_SPACE.0,
                HotkeyKey::Tab => VK_TAB.0,
                HotkeyKey::Function(number) => VK_F1.0 + u16::from(number) - 1,
                // Letters and digits have their own character as key code.
                HotkeyKey::Character(character) => character as u16,
            }
    }

    pub fn is_hotkey(self, hotkey: Hotkey) -> bool {
        self.is_key(hotkey.key)
            && is_down(VK_CONTROL) == hotkey.control
            && (self.is_alt_down || is_down(VK_MENU)) == hotkey.alt
            && is_down(VK_SHIFT) == hotkey.shift
            && !is_down(VK_LWIN)
            && !is_down(VK_RWIN)
    }
}

thread_local! {
    /// The dead key pressed last, until another key uses it up.
    static DEAD_KEY: Cell<Option<char>> = const { Cell::new(None) };
}

pub fn forget_dead_key() {
    DEAD_KEY.set(None);
}

pub fn is_chord_held() -> bool {
    is_down(VK_CONTROL) || is_down(VK_MENU)
}

pub fn is_anything_held() -> bool {
    const KEYS: [VIRTUAL_KEY; 10] =
        [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2];
    KEYS.into_iter().any(is_down) || DEAD_KEY.get().is_some()
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0.into()) < 0 }
}

pub fn send(edit: &Edit, press: Option<KeyPress>) -> bool {
    let mut inputs = Vec::with_capacity(2 * (edit.backspaces + edit.text.len()) + 1);
    if press.is_none() {
        release_modifiers(&mut inputs);
    }
    for _ in 0..edit.backspaces {
        inputs.push(input(VK_BACK, BACKSPACE_SCAN_CODE, KEYBD_EVENT_FLAGS(0)));
        inputs.push(input(VK_BACK, BACKSPACE_SCAN_CODE, KEYEVENTF_KEYUP));
    }
    for unit in edit.text.encode_utf16() {
        inputs.push(input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
        inputs.push(input(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
    }
    // Key-down only: the user's own key-up is still to come.
    if edit.resend_key
        && let Some(press) = press
    {
        let flags = if press.is_extended { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
        inputs.push(input(press.virtual_key, press.scan_code, flags));
    }
    // One batch, so that no other key can land inside it.
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

/// They are not pressed again afterwards: if the user let go meanwhile, they would stay down for good.
fn release_modifiers(inputs: &mut Vec<INPUT>) {
    /// Unassigned. Alt or Win going up without another key in between would open a menu.
    const NO_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

    let extended = KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY;
    let held: Vec<_> = [
        (VK_LCONTROL, 0x1D, KEYEVENTF_KEYUP),
        (VK_RCONTROL, 0x1D, extended),
        (VK_LSHIFT, 0x2A, KEYEVENTF_KEYUP),
        (VK_RSHIFT, 0x36, KEYEVENTF_KEYUP),
        (VK_LMENU, 0x38, KEYEVENTF_KEYUP),
        (VK_RMENU, 0x38, extended),
    ]
    .into_iter()
    .filter(|(key, ..)| is_down(*key))
    .collect();
    if held.iter().any(|(key, ..)| matches!(*key, VK_LMENU | VK_RMENU)) {
        inputs.push(input(NO_KEY, 0, KEYBD_EVENT_FLAGS(0)));
        inputs.push(input(NO_KEY, 0, KEYEVENTF_KEYUP));
    }
    inputs.extend(held.into_iter().map(|(key, scan_code, flags)| input(key, scan_code, flags)));
}

fn input(key: VIRTUAL_KEY, scan_code: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, wScan: scan_code, dwFlags: flags, time: 0, dwExtraInfo: TAG } },
    }
}

/// Returns `None` for keys that change nothing by themselves, such as Shift.
pub fn translate(press: KeyPress, focused_thread: u32) -> Option<Typed> {
    const CARET_MOVED: Typed = Typed::Key(Key::CaretMoved);

    let key = press.virtual_key;
    if matches!(
        key,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_CAPITAL
            | VK_LWIN
            | VK_RWIN
            | VK_NUMLOCK
            | VK_SCROLL
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
    ) {
        return None;
    }

    let control = is_down(VK_CONTROL);
    let alt = press.is_alt_down || is_down(VK_MENU);
    let is_alt_gr = control && alt;
    if key == VK_TAB || ((control || alt) && !is_alt_gr) || is_down(VK_LWIN) || is_down(VK_RWIN) {
        forget_dead_key();
        return Some(Typed::MayMoveFocus);
    }
    if key == VK_PACKET {
        return Some(CARET_MOVED);
    }
    if !is_alt_gr && matches!(key, VK_RETURN | VK_BACK) {
        let key = if key == VK_RETURN { Key::Enter } else { Key::Backspace };
        return Some(match DEAD_KEY.take() {
            Some(dead_key) => Typed::AfterDeadKey(dead_key, key),
            None => Typed::Key(key),
        });
    }

    let layout = unsafe { GetKeyboardLayout(focused_thread) };
    if uses_input_method_editor(layout) {
        return Some(CARET_MOVED);
    }

    let mut state = [0; 256];
    for (key, is_down) in [(VK_SHIFT, is_down(VK_SHIFT)), (VK_CONTROL, control), (VK_MENU, alt)] {
        state[usize::from(key.0)] = if is_down { 0x80 } else { 0 };
    }
    state[usize::from(VK_CAPITAL.0)] = unsafe { GetKeyState(VK_CAPITAL.0.into()) & 1 } as u8;

    let characters = match characters(press, &state, layout) {
        Characters::DeadKey(dead_key) => {
            return Some(match DEAD_KEY.replace(Some(dead_key)) {
                None => Typed::DeadKey,
                Some(_) => Typed::Unknown,
            });
        }
        Characters::Text(characters) => characters,
    };
    if characters.is_empty() {
        // Arrows and function keys leave a dead key waiting.
        return Some(if is_alt_gr { Typed::MayMoveFocus } else { CARET_MOVED });
    }

    let is_waiting_in_app = is_dead_key_waiting(layout);
    Some(match (DEAD_KEY.take(), &characters[..]) {
        (_, [character, ..]) if character.is_control() => CARET_MOVED,
        (Some(dead_key), &[character]) if !is_waiting_in_app => before_app_sees(dead_key, character),
        (None, _) if is_waiting_in_app => after_app_should_have_seen(press, &characters, &state, layout),
        (_, &[character]) => Typed::Key(Key::Char(character)),
        (Some(_), &[dead_key, character]) => Typed::AfterDeadKey(dead_key, Key::Char(character)),
        _ => CARET_MOVED,
    })
}

enum Characters {
    DeadKey(char),
    Text(Vec<char>),
}

fn characters(press: KeyPress, state: &[u8; 256], layout: HKL) -> Characters {
    let mut buffer = [0; 8];
    let (key, scan_code) = (press.virtual_key.0.into(), press.scan_code.into());
    let length = unsafe { ToUnicodeEx(key, scan_code, state, &mut buffer, KEEP_DEAD_KEY, Some(layout)) };
    let units = &buffer[..(length.unsigned_abs() as usize).min(buffer.len())];
    let characters: Vec<char> =
        char::decode_utf16(units.iter().copied()).map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER)).collect();
    match characters[..] {
        [dead_key, ..] if length < 0 => Characters::DeadKey(dead_key),
        _ => Characters::Text(characters),
    }
}

/// True if the focused app has seen a dead key and not yet the key after it.
fn is_dead_key_waiting(layout: HKL) -> bool {
    let space = KeyPress { virtual_key: VK_SPACE, scan_code: 0x39, is_extended: false, is_alt_down: false };
    match characters(space, &[0; 256], layout) {
        Characters::Text(text) => text != [' '],
        Characters::DeadKey(_) => true,
    }
}

/// The app lags behind and has not seen the dead key yet, so Windows gave the character without its accent.
/// Only pairs that every layout combines alike are known here.
fn before_app_sees(dead_key: char, character: char) -> Typed {
    let (plain, accented) = match dead_key {
        '\'' | '\u{B4}' => ("aeiouAEIOU", "\u{E1}\u{E9}\u{ED}\u{F3}\u{FA}\u{C1}\u{C9}\u{CD}\u{D3}\u{DA}"),
        '`' => ("aeiouAEIOU", "\u{E0}\u{E8}\u{EC}\u{F2}\u{F9}\u{C0}\u{C8}\u{CC}\u{D2}\u{D9}"),
        '^' => ("aeiouAEIOU", "\u{E2}\u{EA}\u{EE}\u{F4}\u{FB}\u{C2}\u{CA}\u{CE}\u{D4}\u{DB}"),
        '"' | '\u{A8}' => ("aeiouAEIOU", "\u{E4}\u{EB}\u{EF}\u{F6}\u{FC}\u{C4}\u{CB}\u{CF}\u{D6}\u{DC}"),
        '~' => ("anoANO", "\u{E3}\u{F1}\u{F5}\u{C3}\u{D1}\u{D5}"),
        _ => ("", ""),
    };
    if character == ' ' {
        return Typed::Key(Key::Char(dead_key));
    }
    let combined = plain.chars().zip(accented.chars()).find(|(plain, _)| *plain == character);
    combined.map_or(Typed::Unknown, |(_, accented)| Typed::Key(Key::Char(accented)))
}

/// The app lags behind and has not used up a dead key yet, so Windows wrongly combined it with this key.
fn after_app_should_have_seen(press: KeyPress, wrong: &[char], state: &[u8; 256], layout: HKL) -> Typed {
    if press.virtual_key == VK_SPACE {
        return Typed::Key(Key::Char(' '));
    }
    if let &[_, character] = wrong {
        return Typed::Key(Key::Char(character));
    }
    let code = u32::from(press.virtual_key.0);
    let letter = char::from_u32(unsafe { MapVirtualKeyExW(code, MAPVK_VK_TO_CHAR, Some(layout)) });
    match letter {
        Some(letter) if letter.is_alphabetic() => {
            let is_shifted = state[usize::from(VK_SHIFT.0)] != 0;
            let is_capital = is_shifted != (state[usize::from(VK_CAPITAL.0)] != 0);
            let cased = if is_capital { letter.to_uppercase().next() } else { letter.to_lowercase().next() };
            Typed::Key(Key::Char(cased.unwrap_or(letter)))
        }
        _ => Typed::Unknown,
    }
}

/// Chinese, Japanese and Korean input turns keys into other text after the hook has seen them.
fn uses_input_method_editor(layout: HKL) -> bool {
    matches!(layout.0 as usize & 0x3FF, 0x04 | 0x11 | 0x12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combines_common_accents_when_the_app_lags() {
        let typed = |character| Typed::Key(Key::Char(character));
        assert_eq!(before_app_sees('\u{B4}', 'a'), typed('\u{E1}'));
        assert_eq!(before_app_sees('\'', 'U'), typed('\u{DA}'));
        assert_eq!(before_app_sees('~', 'n'), typed('\u{F1}'));
        assert_eq!(before_app_sees('\u{A8}', 'u'), typed('\u{FC}'));
        assert_eq!(before_app_sees('^', ' '), typed('^'));
        assert_eq!(before_app_sees('\'', 't'), Typed::Unknown);
    }
}
