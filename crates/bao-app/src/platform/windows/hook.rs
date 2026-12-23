use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HHOOK, KBDLLHOOKSTRUCT, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
    WM_SYSKEYUP, WM_XBUTTONDOWN,
};

use super::focus::Focus;
use super::keyboard::{self, KeyPress};
use super::thread::with_engine;
use crate::Result;

/// Without the mouse hook a click could move the caret unseen, so it is both or neither.
pub struct Hook {
    _keyboard: Installed,
    _mouse: Installed,
}

struct Installed(HHOOK);

impl Drop for Installed {
    fn drop(&mut self) {
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

impl Hook {
    pub fn install() -> Result<Self> {
        keyboard::forget_dead_key();
        unsafe {
            let module = GetModuleHandleW(None)?.into();
            Ok(Self {
                _keyboard: Installed(SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_keyboard), Some(module), 0)?),
                _mouse: Installed(SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(module), 0)?),
            })
        }
    }
}

unsafe extern "system" fn on_keyboard(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo != keyboard::TAG {
            let press = KeyPress::from(key);
            if let Some(typed) = keyboard::translate(press, Focus::current().thread())
                && with_engine(|engine| engine.on_key(press, typed))
            {
                return LRESULT(1);
            }
        }
    }
    if code >= 0 && matches!(message.0 as u32, WM_KEYUP | WM_SYSKEYUP) {
        let key = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo != keyboard::TAG {
            with_engine(|engine| engine.on_key_up(KeyPress::from(key)));
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

unsafe extern "system" fn on_mouse(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && matches!(message.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN) {
        with_engine(|engine| engine.on_caret_left());
    }
    if code >= 0 && matches!(message.0 as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        with_engine(|engine| engine.on_scroll());
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}
