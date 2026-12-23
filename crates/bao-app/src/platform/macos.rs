//! Not written yet. Each note names the macOS API to use. See `platform/mod.rs` for what each item must do.
//!
//! The app needs the Accessibility permission for all of it. `AXIsProcessTrustedWithOptions` asks the user.

use std::path::{Path, PathBuf};

use bao_core::Edit;
use tao::event_loop::{EventLoop, EventLoopBuilder};
use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};

use super::{App, Bounds, HintContent};
use crate::Result;
use crate::engine::Engine;
use crate::hotkey::{Hotkey, HotkeyKey};

#[rustfmt::skip]
pub const DEFAULT_EXCLUDED_APPS: &[&str] = &[
    "Terminal", "iTerm2", "WezTerm", "Alacritty", "kitty", "Ghostty",
    "Code", "Cursor", "Xcode", "IntelliJ IDEA", "PyCharm", "WebStorm", "Sublime Text", "Zed", "Neovide",
    "Keychain Access", "Passwords", "KeePassXC", "1Password", "Bitwarden",
    "Windows App",
];

/// Tasks can go through an `mpsc` channel, with a `CFRunLoopSource` to wake the thread.
#[derive(Clone)]
pub struct Remote;

impl Remote {
    pub fn post(&self, _task: impl FnOnce(&mut Engine) + Send + 'static) {
        todo!("CFRunLoopSourceSignal, then CFRunLoopWakeUp")
    }
}

pub struct EngineThread;

impl EngineThread {
    pub fn start(_build: impl FnOnce(Remote) -> Result<Engine> + Send + 'static) -> Result<Self> {
        // Focus: NSWorkspace didActivateApplicationNotification, plus an AXObserver on the front app for
        // kAXFocusedUIElementChangedNotification.
        // Wake: NSWorkspace didWakeNotification and sessionDidBecomeActiveNotification, and the distributed
        // notification com.apple.screenIsUnlocked.
        todo!("a thread with the user-interactive quality of service that runs CFRunLoopRun")
    }

    pub fn remote(&self) -> &Remote {
        todo!()
    }
}

impl Drop for EngineThread {
    fn drop(&mut self) {
        todo!("CFRunLoopStop, then join the thread")
    }
}

pub struct Hook;

impl Hook {
    pub fn install() -> Result<Self> {
        // CGEventTapCreate on the session tap for keyDown, keyUp, scrollWheel and the mouse-down events. Turn it on again with
        // CGEventTapEnable when it gets kCGEventTapDisabledByTimeout.
        // Text: CGEventKeyboardGetUnicodeString gives no dead keys, so use UCKeyTranslate with a dead-key state of our
        // own and the layout from TISCopyCurrentKeyboardLayoutInputSource. Input methods count as `Typed::Key(CaretMoved)`.
        // Shortcuts: Command, Control. Option types characters, but Option+Backspace deletes a word.
        // Skip events whose kCGEventSourceUserData holds our tag.
        todo!("CGEventTapCreate")
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        todo!("CGEventTapEnable(false), then CFMachPortInvalidate")
    }
}

/// The key code and flags of the `CGEvent`.
#[derive(Clone, Copy)]
pub struct KeyPress;

impl KeyPress {
    pub fn is_key(self, _key: HotkeyKey) -> bool {
        todo!("compare the key code, such as kVK_Space")
    }

    pub fn is_hotkey(self, _hotkey: Hotkey) -> bool {
        // Ctrl+Space switches the input source on many Macs, so another default may be better here.
        todo!("is_key, and exactly these flags of the CGEvent")
    }
}

pub fn send(_edit: &Edit, _press: Option<KeyPress>) -> bool {
    todo!("CGEventPost, with CGEventKeyboardSetUnicodeString for the text and kCGEventSourceUserData for the tag")
}

pub fn is_chord_held() -> bool {
    todo!("CGEventSourceFlagsState: Command, Control or Option")
}

pub fn is_anything_held() -> bool {
    todo!("CGEventSourceFlagsState, CGEventSourceButtonState, and the dead-key state kept by the hook")
}

/// The process id of the front app, and a number that changes with each focus notification. Asking the app itself would
/// block.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Focus;

impl Focus {
    pub fn current() -> Self {
        todo!("NSWorkspace.frontmostApplication, or the value kept by the notifications")
    }

    pub fn process_id(self) -> u32 {
        todo!()
    }

    pub fn app(self) -> Option<App> {
        todo!(
            "NSRunningApplication: localizedName and bundleURL. The shell is Finder's desktop, Dock and SystemUIServer"
        )
    }
}

impl App {
    pub fn display_name(&self) -> String {
        self.name.clone()
    }
}

pub struct FieldReader;

impl FieldReader {
    pub fn new() -> Result<Self> {
        todo!("AXUIElementCreateSystemWide, then AXUIElementSetMessagingTimeout")
    }

    pub fn is_correctable(&self, _focus: Focus) -> Result<bool> {
        // IsSecureEventInputEnabled means no, whatever the field says.
        // kAXFocusedUIElementAttribute: refuse the subrole AXSecureTextField, accept the roles AXTextField, AXTextArea and
        // AXComboBox if kAXValueAttribute can be set.
        todo!("IsSecureEventInputEnabled, then AXUIElementCopyAttributeValue")
    }

    pub fn caret_bounds(&self, _focus: Focus) -> Option<Bounds> {
        todo!("kAXBoundsForRangeParameterizedAttribute, then the field's kAXPositionAttribute and kAXSizeAttribute")
    }

    pub fn text_before_caret(&self, _length: usize) -> Result<Option<String>> {
        todo!("kAXSelectedTextRangeAttribute, then kAXStringForRangeParameterizedAttribute")
    }
}

/// An NSPanel with the nonactivatingPanel style, the statusBar level and ignoresMouseEvents. AppKit wants it on the main
/// thread, so `show` and `hide` should dispatch there.
pub struct Hint;

impl Hint {
    pub fn start() -> Result<Self> {
        todo!("NSPanel")
    }

    pub fn show(&self, _content: HintContent) {
        todo!("dispatch_async to the main queue, then orderFrontRegardless")
    }

    pub fn hide(&self) {
        todo!("orderOut")
    }
}

pub mod start_at_login {
    use crate::Result;

    pub const LABEL: &str = "Start at login";

    pub fn is_enabled() -> bool {
        todo!("SMAppService.mainApp.status")
    }

    pub fn set_enabled(_is_enabled: bool) -> Result<()> {
        todo!("SMAppService.mainApp.register or unregister")
    }
}

pub fn new_event_loop<T>() -> EventLoop<T> {
    let mut events = EventLoopBuilder::with_user_event().build();
    // No Dock icon.
    events.set_activation_policy(ActivationPolicy::Accessory);
    events
}

pub fn settings_folder() -> Result<PathBuf> {
    let home = std::env::home_dir().ok_or("There is no home folder.")?;
    Ok(home.join("Library/Application Support/Bao"))
}

pub fn open_in_editor(path: &Path) -> Result<()> {
    std::process::Command::new("open").arg("-t").arg(path).spawn()?;
    Ok(())
}

pub fn start_ollama() -> bool {
    std::process::Command::new("open").args(["-g", "-j", "-a", "Ollama"]).status().is_ok_and(|status| status.success())
}

pub fn show_message(_text: &str) {
    todo!("CFUserNotificationDisplayAlert, which may be called from any thread")
}

pub fn tray_icon_size() -> u32 {
    // Menu bar icons are 18 points high.
    36
}

pub fn app_icon(_size: u32) -> Result<tray_icon::Icon> {
    todo!("NSBundle.mainBundle's icon, drawn into RGBA pixels for Icon::from_rgba")
}

pub struct SingleInstance;

impl SingleInstance {
    pub fn claim() -> Option<Self> {
        todo!("flock on a file in the settings folder")
    }
}

pub struct Process;

impl Process {
    pub fn open(_id: u32) -> Option<Self> {
        todo!("kqueue with EVFILT_PROC and NOTE_EXIT")
    }

    pub fn wait(&self) {
        todo!("kevent")
    }
}
