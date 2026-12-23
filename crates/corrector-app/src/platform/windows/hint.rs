use std::cell::{Cell, RefCell};
use std::sync::mpsc::{Receiver, Sender, channel};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

use crate::Result;
use crate::platform::HintContent;

use super::hint_card::Card;

const CHANGED: u32 = WM_APP;

/// Between the caret and the hint, in points of 1/96 inch.
const GAP: i32 = 6;

const FADE: usize = 1;
const FADE_STEP_MS: u32 = 15;
const FADE_STEPS: u8 = 7;

/// A small window under the caret that shows what the hotkey would change. It has its own thread, so that drawing
/// never holds up a key.
pub struct Hint {
    window: isize,
    contents: Sender<Option<HintContent>>,
}

thread_local! {
    static CONTENTS: RefCell<Option<Receiver<Option<HintContent>>>> = const { RefCell::new(None) };
    static SHOWN: RefCell<Option<Card>> = const { RefCell::new(None) };
    static FADED: Cell<u8> = const { Cell::new(0) };
}

impl Hint {
    pub fn start() -> Result<Self> {
        let (contents, waiting) = channel();
        let (started, starting) = channel();
        std::thread::spawn(move || {
            CONTENTS.set(Some(waiting));
            let window = create_window();
            let is_ready = window.is_ok();
            let _ = started.send(window.map(|window| window.0 as isize));
            if is_ready {
                let mut message = MSG::default();
                while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
                    unsafe { DispatchMessageW(&message) };
                }
            }
        });
        Ok(Self { window: starting.recv()??, contents })
    }

    pub fn show(&self, content: HintContent) {
        self.change(Some(content));
    }

    pub fn hide(&self) {
        self.change(None);
    }

    fn change(&self, content: Option<HintContent>) {
        if self.contents.send(content).is_ok() {
            self.post(CHANGED);
        }
    }

    fn post(&self, message: u32) {
        let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), message, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Hint {
    fn drop(&mut self) {
        self.post(WM_CLOSE);
    }
}

fn create_window() -> Result<HWND> {
    let class = w!("Corrector.Hint");
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        });
        // Layered and transparent together let clicks through to the app below.
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
        let window =
            CreateWindowExW(style, class, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)?;
        SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA)?;
        // Windows 10 has no rounded corners, which does no harm.
        let corners = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corners).cast(),
            size_of_val(&corners) as u32,
        );
        Ok(window)
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        CHANGED => {
            let newest = CONTENTS.with_borrow(|contents| contents.as_ref().and_then(|c| c.try_iter().last()));
            match newest {
                Some(Some(content)) => show(window, content),
                Some(None) => {
                    let _ = unsafe { ShowWindow(window, SW_HIDE) };
                    // What was typed should not stay in memory longer than needed.
                    SHOWN.take();
                }
                None => {}
            }
        }
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            let canvas = unsafe { BeginPaint(window, &mut paint) };
            SHOWN.with_borrow(|card| {
                if let Some(Err(error)) = card.as_ref().map(|card| card.draw(canvas)) {
                    eprintln!("Cannot draw the hint: {error}");
                }
            });
            let _ = unsafe { EndPaint(window, &paint) };
        }
        WM_TIMER => fade(window, FADED.get() + 1),
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(window) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn show(window: HWND, content: HintContent) {
    let caret = content.caret;
    unsafe {
        let monitor = MonitorFromPoint(POINT { x: caret.left, y: caret.bottom }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);

        let card = match Card::new(&content, dpi) {
            Ok(card) => card,
            Err(error) => return eprintln!("Cannot lay out the hint: {error}"),
        };
        let SIZE { cx: width, cy: height } = card.size;
        let gap = GAP * dpi as i32 / 96;
        let area = info.rcWork;
        let left = caret.left.min(area.right - width - gap).max(area.left + gap);
        let below = caret.bottom + gap;
        let top = if below + height <= area.bottom { below } else { (caret.top - gap - height).max(area.top) };

        let border = card.border();
        let _ =
            DwmSetWindowAttribute(window, DWMWA_BORDER_COLOR, (&raw const border).cast(), size_of_val(&border) as u32);
        SHOWN.set(Some(card));
        // A better proposal for the same text only replaces what is there.
        let is_new = !IsWindowVisible(window).as_bool();
        if is_new {
            fade(window, if has_animations() { 0 } else { FADE_STEPS });
        }
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), left, top, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(window), None, false);
        let _ = UpdateWindow(window);
    }
}

/// Shows the window at this step of fading in.
fn fade(window: HWND, step: u8) {
    let step = step.min(FADE_STEPS);
    FADED.set(step);
    unsafe {
        let _ = SetLayeredWindowAttributes(
            window,
            COLORREF(0),
            (255 * u32::from(step) / u32::from(FADE_STEPS)) as u8,
            LWA_ALPHA,
        );
        if step == 0 {
            SetTimer(Some(window), FADE, FADE_STEP_MS, None);
        } else if step == FADE_STEPS {
            let _ = KillTimer(Some(window), FADE);
        }
    }
}

/// Whether the user lets Windows animate things.
fn has_animations() -> bool {
    let mut is_on = BOOL(1);
    let flags = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    let _ = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some((&raw mut is_on).cast()), flags) };
    is_on.as_bool()
}
