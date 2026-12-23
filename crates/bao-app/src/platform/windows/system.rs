use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::process::Command;

use tao::event_loop::{EventLoop, EventLoopBuilder};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::{
    CreateMutexW, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, MB_ICONWARNING, MB_SETFOREGROUND, MessageBoxW, SM_CXSMICON,
};
use windows::core::{HSTRING, w};

use crate::Result;

#[rustfmt::skip]
pub const DEFAULT_EXCLUDED_APPS: &[&str] = &[
    "WindowsTerminal", "wezterm-gui", "alacritty", "conhost", "cmd", "powershell", "pwsh", "mintty", "putty", "kitty",
    "Code", "Cursor", "devenv", "rider64", "idea64", "pycharm64", "webstorm64", "sublime_text", "zed", "nvim-qt",
    "KeePass", "KeePassXC", "1Password", "Bitwarden",
    "mstsc",
];

pub fn new_event_loop<T>() -> EventLoop<T> {
    EventLoopBuilder::with_user_event().build()
}

pub fn settings_folder() -> Result<PathBuf> {
    let folder = std::env::var_os("APPDATA").ok_or("Windows did not say where settings go.")?;
    Ok(Path::new(&folder).join("Bao"))
}

pub fn open_in_editor(path: &Path) -> Result<()> {
    Command::new("notepad.exe").arg(path).spawn()?;
    Ok(())
}

pub fn start_ollama() -> bool {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut command = Command::new("ollama");
    command.arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    command.creation_flags(CREATE_NO_WINDOW).spawn().is_ok()
}

pub fn show_message(text: &str) {
    let text = HSTRING::from(text);
    unsafe { MessageBoxW(None, &text, w!("Bao"), MB_ICONWARNING | MB_SETFOREGROUND) };
}

pub fn tray_icon_size() -> u32 {
    unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32
}

/// `build.rs` puts it in the program.
pub fn app_icon(size: u32) -> Result<tray_icon::Icon> {
    Ok(tray_icon::Icon::from_resource(1, Some((size, size)))?)
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct SingleInstance {
    _mutex: OwnedHandle,
}

impl SingleInstance {
    pub fn claim() -> Option<Self> {
        unsafe {
            let mutex = CreateMutexW(None, false, w!("Local\\Bao.SingleInstance")).ok()?;
            let is_first = GetLastError() != ERROR_ALREADY_EXISTS;
            let instance = Self { _mutex: OwnedHandle(mutex) };
            is_first.then_some(instance)
        }
    }
}

pub struct Process(OwnedHandle);

impl Process {
    pub fn open(id: u32) -> Option<Self> {
        let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, id) }.ok()?;
        Some(Self(OwnedHandle(process)))
    }

    pub fn wait(&self) {
        unsafe { WaitForSingleObject(self.0.0, INFINITE) };
    }
}

pub mod start_at_login {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };
    use windows::core::PCWSTR;

    use super::*;

    pub const LABEL: &str = "Start with Windows";

    const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const NAME: PCWSTR = w!("Bao");

    fn command() -> Result<String> {
        Ok(format!("\"{}\"", std::env::current_exe()?.display()))
    }

    pub fn is_enabled() -> bool {
        let mut buffer = [0u16; 1024];
        let mut size = size_of_val(&buffer) as u32;
        let data = buffer.as_mut_ptr().cast::<c_void>();
        let result =
            unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, NAME, RRF_RT_REG_SZ, None, Some(data), Some(&mut size)) };
        let text = String::from_utf16_lossy(&buffer[..(size as usize / 2).min(buffer.len())]);
        let text = text.trim_end_matches('\0').to_lowercase();
        result.is_ok() && command().is_ok_and(|command| command.to_lowercase() == text)
    }

    pub fn set_enabled(is_enabled: bool) -> Result<()> {
        let result = if is_enabled {
            let command: Vec<u16> = command()?.encode_utf16().chain([0]).collect();
            let data = command.as_ptr().cast::<c_void>();
            unsafe {
                RegSetKeyValueW(HKEY_CURRENT_USER, KEY, NAME, REG_SZ.0, Some(data), size_of_val(&command[..]) as u32)
            }
        } else {
            match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) } {
                ERROR_FILE_NOT_FOUND => return Ok(()),
                result => result,
            }
        };
        Ok(result.ok()?)
    }
}
