//! Everything that depends on the operating system. The rest of the app uses only what is described here, so a
//! new system needs one module that provides all of it:
//!
//! # The hook thread
//!
//! - `EngineThread::start(build)` starts a high-priority thread, calls `build(remote)` on it to create the
//!   `Engine`, and returns once that has succeeded or failed. The thread then runs the system's event loop and calls
//!   - `Engine::on_focus_changed` when the focused window or field changes, also while paused,
//!   - `Engine::on_wake` after sleep, unlock or reconnect, when the system may have dropped the hook.
//!
//!   A panic in the engine must be caught, followed by `Engine::on_caret_left`, and the key let through.
//!   Dropping `EngineThread` drops the engine on its own thread and waits for that.
//! - `Remote`, from `EngineThread::remote()` or `build`, is `Clone + Send`. `Remote::post(task)` runs `task(&mut
//!   Engine)` on the hook thread, in order, and never blocks.
//! - `Hook::install()` starts watching keys and clicks on the hook thread until the `Hook` is dropped. It calls
//!   - `Engine::on_key(press, typed)` for each key-down, including repeats, before the app sees it. If the answer
//!     is true, the key must not reach the app. Modifier keys and our own events are left out.
//!   - `Engine::on_caret_left` when a mouse button goes down.
//!   - `Engine::on_key_up(press)` when a key goes up, and `Engine::on_scroll` when the mouse wheel turns.
//! - `KeyPress` is what `send` needs to press the same key again. `is_key(key)` compares only the key, and
//!   `is_hotkey(hotkey)` also wants exactly its modifiers held.
//!
//! # Keyboard output. Called on the hook thread only.
//!
//! - `send(&edit, press)` presses Backspace `edit.backspaces` times, types `edit.text`, and presses `press` again if
//!   `edit.resend_key`. All in one go, so that no other key lands in between, and marked so that our hook ignores
//!   it. Without a `press`, it first releases modifiers that are held, because the hotkey may still be down.
//!   Returns false if nothing was sent.
//! - `is_chord_held()` is true while a key is down that turns Backspace into a shortcut.
//! - `is_anything_held()` is true while any modifier or mouse button is down, or a dead key is waiting for its letter.
//!
//! # Focus
//!
//! - `Focus` is a small `Copy + Eq + Send` name for the window and field that receive the keys. `Focus::current()`
//!   and `process_id()` must be cheap and never block. `Focus::app()` is the `App` it belongs to, or `None` for our
//!   own process or if unknown.
//! - `App::display_name()` is the name people know. It may read files.
//! - `FieldReader` asks the focused field about itself. It lives on the worker thread and may take up to about a
//!   second, but not longer.
//!   - `is_correctable(focus)` is true only for a field that is known to take text and known not to be a password.
//!   - `text_before_caret(length)` returns up to `length` UTF-16 units before the caret, or `None` if the field cannot
//!     tell. If text is selected it returns an empty string, because Backspace would delete the selection.
//!     It fails if the app does not answer. Only call it after `is_correctable` said yes.
//!
//!   - `caret_bounds(focus)` is where the caret is on the screen, or else the field, or else the window.
//!
//! # The hint
//!
//! - `Hint::start()` prepares a small window that never takes the focus, lets clicks through and floats above other
//!   windows. `show(HintContent)` puts it just below the caret, or above if there is no room. `hide()` takes it away.
//!   Both are called on the hook thread and must not block.
//!
//! # The rest
//!
//! - `DEFAULT_EXCLUDED_APPS` lists the terminals, code editors and password managers of the system by `App::name`.
//! - `start_at_login` has `LABEL`, `is_enabled()` and `set_enabled(bool)`. The system is the only record of it.
//! - `settings_folder()`, `open_in_editor(path)`, `tray_icon_size()` in pixels, `app_icon(size)`, and
//!   `new_event_loop()` for the tray.
//! - `start_ollama()` starts the Ollama server without a window if it is installed. Returns false if it cannot.
//! - `show_message(text)` shows an alert and returns when it is closed. It is called from any thread.
//! - `SingleInstance::claim()` returns `None` if Bao already runs for this user.
//! - `Process::open(id)` returns `None` if there is no such process. `wait()` returns when it has ended.

use bao_core::{Key, Piece};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

/// What one key press will do to the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typed {
    Key(Key),
    /// A dead key, such as an accent. Nothing appears until the next key.
    DeadKey,
    /// The dead key before did not combine with this key, so its own character appears first.
    AfterDeadKey(char, Key),
    /// Some text, but it cannot be told which.
    Unknown,
    /// Tab or a shortcut.
    MayMoveFocus,
}

/// In screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// The corrected text, and the hotkey that applies it.
pub struct HintContent {
    pub hotkey: String,
    pub preview: Vec<Piece>,
    pub caret: Bounds,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// As used in the settings file.
    pub name: String,
    pub path: String,
    /// The taskbar, tray, desktop or Start menu rather than an app.
    pub is_shell: bool,
}
