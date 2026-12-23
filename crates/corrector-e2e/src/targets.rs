use std::fs;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SetFocus, VK_F8, VK_F9, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE, ES_PASSWORD,
    FindWindowExW, GetDlgItem, GetMessageW, GetWindowTextW, GetWindowThreadProcessId, MSG, RegisterClassW,
    SendMessageW, SetWindowTextW, TranslateMessage, WM_APP, WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST,
    WS_SYSMENU, WS_VISIBLE,
};
use windows_sys::core::w;

use crate::process::{Job, TempDir};
use crate::run::press;

/// A window with a text box and a password box.
pub trait Target {
    fn window(&self) -> HWND;
    /// Empties both boxes and focuses one of them.
    fn reset(&self, password: bool) -> Result<(), String>;
    fn read(&self, password: bool) -> String;
}

pub struct OwnWindow(HWND);

const TEXT_BOX: i32 = 1;
const PASSWORD_BOX: i32 = 2;
const RESET: u32 = WM_APP;

impl OwnWindow {
    /// The window lives on its own thread until the process ends.
    pub fn open(rich: bool) -> Result<OwnWindow, String> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || unsafe {
            let _ = sender.send(create_window(rich).map(|window| window as usize));
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        });
        let window = receiver.recv().map_err(|e| e.to_string())??;
        Ok(OwnWindow(window as HWND))
    }
}

impl Target for OwnWindow {
    fn window(&self) -> HWND {
        self.0
    }

    fn reset(&self, password: bool) -> Result<(), String> {
        // Text that vanishes without a key press would look to Corrector as if it were still there.
        press(self.0, VK_RETURN)?;
        std::thread::sleep(std::time::Duration::from_millis(100));
        unsafe { SendMessageW(self.0, RESET, password.into(), 0) };
        Ok(())
    }

    fn read(&self, password: bool) -> String {
        window_text(unsafe { GetDlgItem(self.0, box_id(password)) })
    }
}

fn box_id(password: bool) -> i32 {
    if password { PASSWORD_BOX } else { TEXT_BOX }
}

unsafe fn create_window(rich: bool) -> Result<HWND, String> {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: w!("CorrectorE2E"),
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        let create = |ex_style, class, title, style, [x, y, width, height]: [i32; 4], parent, id: i32| {
            let window = CreateWindowExW(
                ex_style,
                class,
                title,
                style | WS_VISIBLE,
                x,
                y,
                width,
                height,
                parent,
                id as _,
                instance,
                null(),
            );
            if window.is_null() { Err(std::io::Error::last_os_error().to_string()) } else { Ok(window) }
        };

        let title = w!("Corrector end-to-end test");
        let window = create(
            WS_EX_TOPMOST,
            class.lpszClassName,
            title,
            WS_CAPTION | WS_SYSMENU,
            [200, 200, 700, 290],
            null_mut(),
            0,
        )?;
        let text_class = if rich {
            LoadLibraryW(w!("msftedit.dll"));
            w!("RICHEDIT50W")
        } else {
            w!("EDIT")
        };
        let child = WS_CHILD | WS_BORDER;
        let multiline = (ES_MULTILINE | ES_AUTOVSCROLL) as u32;
        let password = (ES_PASSWORD | ES_AUTOHSCROLL) as u32;
        create(0, text_class, null(), child | multiline, [10, 10, 660, 180], window, TEXT_BOX)?;
        create(0, w!("EDIT"), null(), child | password, [10, 200, 660, 30], window, PASSWORD_BOX)?;
        Ok(window)
    }
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if message != RESET {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        SetWindowTextW(GetDlgItem(window, TEXT_BOX), w!(""));
        SetWindowTextW(GetDlgItem(window, PASSWORD_BOX), w!(""));
        SetFocus(GetDlgItem(window, box_id(wparam != 0)));
        0
    }
}

const EDGE: &str = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe";

// F8 and F9 clear and focus a field; Enter does nothing; the title mirrors the value so it can be read from outside.
const PAGE: &str = r#"<!doctype html><meta charset=utf-8><title>[]</title>
<textarea id=a rows=8 cols=80 spellcheck=false></textarea><input id=p type=password>
<script>
const show = e => document.title = '[' + e.target.value.replace(/ /g, '\u2423') + ']';
a.oninput = p.oninput = show;
onkeydown = e => { if (e.key === 'Enter') e.preventDefault();
  const t = e.key === 'F8' ? a : e.key === 'F9' ? p : null;
  if (t) { e.preventDefault(); a.value = p.value = ''; document.title = '[]'; t.focus(); } };
a.focus();
</script>
"#;

/// Field order matters: Edge must be gone before its profile can be deleted.
pub struct EdgeWindow {
    window: HWND,
    edge: Child,
    _job: Job,
    _dir: TempDir,
}

impl EdgeWindow {
    pub fn open() -> Result<EdgeWindow, String> {
        let dir = TempDir::new().map_err(|e| e.to_string())?;
        let page = dir.path().join("page.html");
        fs::write(&page, PAGE).map_err(|e| e.to_string())?;
        let job = Job::new().map_err(|e| e.to_string())?;
        let edge = job.spawn(
            Command::new(EDGE)
                .arg(format!("--user-data-dir={}", dir.path().join("profile").display()))
                .args(["--no-first-run", "--no-default-browser-check", "--disable-sync", "--window-size=800,400"])
                .arg(format!("--app={}", file_url(&page)))
                .stderr(Stdio::null()),
        )?;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(15) {
            if let Some(window) = page_window(edge.id()) {
                return Ok(EdgeWindow { window, edge, _job: job, _dir: dir });
            }
            sleep(Duration::from_millis(100));
        }
        Err("the Edge window did not appear".into())
    }

    pub fn process_id(&self) -> u32 {
        self.edge.id()
    }
}

impl Target for EdgeWindow {
    fn window(&self) -> HWND {
        self.window
    }

    fn reset(&self, password: bool) -> Result<(), String> {
        press(self.window, if password { VK_F9 } else { VK_F8 })?;
        // Corrector takes a moment to check the field. Then Enter tells it that a line starts here.
        sleep(Duration::from_millis(500));
        press(self.window, VK_RETURN)
    }

    fn read(&self, _password: bool) -> String {
        let title = window_text(self.window);
        match (title.find('['), title.rfind(']')) {
            (Some(start), Some(end)) if start < end => title[start + 1..end].replace('\u{2423}', " "),
            _ => title,
        }
    }
}

fn file_url(path: &Path) -> String {
    let path = path.to_string_lossy().replace('%', "%25").replace('#', "%23").replace(' ', "%20");
    format!("file:///{}", path.replace('\\', "/"))
}

fn page_window(process: u32) -> Option<HWND> {
    let mut window = null_mut();
    loop {
        window = unsafe { FindWindowExW(null_mut(), window, w!("Chrome_WidgetWin_1"), null()) };
        if window.is_null() {
            return None;
        }
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, &mut owner) };
        if owner == process && window_text(window).starts_with('[') {
            return Some(window);
        }
    }
}

fn window_text(window: HWND) -> String {
    let mut text = [0u16; 2048];
    let length = unsafe { GetWindowTextW(window, text.as_mut_ptr(), text.len() as i32) };
    String::from_utf16_lossy(&text[..length as usize])
}
