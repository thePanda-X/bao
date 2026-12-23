use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GUITHREADINFO, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
};
use windows::core::{HSTRING, PWSTR, w};

use crate::platform::App;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    window: isize,
    control: isize,
    thread: u32,
}

impl Focus {
    pub fn current() -> Self {
        unsafe {
            let window = GetForegroundWindow();
            let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            let is_known = GetGUIThreadInfo(GetWindowThreadProcessId(window, None), &mut info).is_ok();
            let control = if is_known && !info.hwndFocus.is_invalid() { info.hwndFocus } else { window };
            Self {
                window: window.0 as isize,
                control: control.0 as isize,
                thread: GetWindowThreadProcessId(control, None),
            }
        }
    }

    pub fn control(self) -> HWND {
        HWND(self.control as _)
    }

    pub fn thread(self) -> u32 {
        self.thread
    }

    pub fn process_id(self) -> u32 {
        process_id(HWND(self.window as _))
    }

    pub fn app(self) -> Option<App> {
        let window = HWND(self.window as _);
        let class = class_name(window);
        // A classic console window claims to belong to whatever program runs inside it.
        if class == "ConsoleWindowClass" {
            return Some(App { name: "conhost".into(), path: String::new(), is_shell: false });
        }

        // Store apps are drawn inside a shared frame. The app itself owns the inner window.
        let inner = if class == "ApplicationFrameWindow" {
            unsafe { FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None) }.ok()
        } else {
            None
        };
        let process = process_id(inner.unwrap_or(window));
        if process == std::process::id() {
            return None;
        }
        let path = process_path(process)?;
        let name = Path::new(&path).file_stem()?.to_string_lossy().into_owned();
        // Shell replacements own the taskbar too, so the process name alone is not enough.
        let is_shell = match name.to_ascii_lowercase().as_str() {
            _ if matches!(class.as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") => true,
            "explorer" => class != "CabinetWClass",
            "shellexperiencehost" | "startmenuexperiencehost" => true,
            _ => false,
        };
        Some(App { name, path, is_shell })
    }
}

pub fn class_name(window: HWND) -> String {
    let mut buffer = [0; 256];
    let length = unsafe { GetClassNameW(window, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length as usize])
}

fn process_id(window: HWND) -> u32 {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn process_path(id: u32) -> Option<String> {
    let mut buffer = [0; 1024];
    let mut length = buffer.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(&buffer[..length as usize]))
}

impl App {
    /// Such as "Google Chrome" for chrome.exe.
    pub fn display_name(&self) -> String {
        file_description(&self.path).unwrap_or_else(|| self.name.clone())
    }
}

fn file_description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    unsafe {
        let mut info = vec![0u8; GetFileVersionInfoSizeW(&path, None) as usize];
        GetFileVersionInfoW(&path, None, info.len() as u32, info.as_mut_ptr().cast()).ok()?;
        let query = |name: &str| {
            let (mut value, mut length) = (std::ptr::null_mut(), 0);
            VerQueryValueW(info.as_ptr().cast(), &HSTRING::from(name), &mut value, &mut length)
                .as_bool()
                .then_some((value, length as usize))
                .filter(|(_, length)| *length > 0)
        };
        let (languages, _) = query("\\VarFileInfo\\Translation")?;
        let [language, code_page] = *languages.cast::<[u16; 2]>();
        let (text, length) = query(&format!("\\StringFileInfo\\{language:04x}{code_page:04x}\\FileDescription"))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text.cast::<u16>(), length));
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}
