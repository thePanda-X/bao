use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterSuspendResumeNotification;
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_FOCUS,
    EVENT_SYSTEM_FOREGROUND, GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PostMessageW,
    PostQuitMessage, RegisterClassW, WINDOW_EX_STYLE, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE,
    WM_DESTROY, WM_POWERBROADCAST, WM_WTSSESSION_CHANGE, WNDCLASSW, WS_POPUP, WTS_CONSOLE_CONNECT, WTS_REMOTE_CONNECT,
    WTS_SESSION_UNLOCK,
};
use windows::core::w;

use crate::Result;
use crate::engine::Engine;

type Task = Box<dyn FnOnce(&mut Engine) + Send>;

const TASKS_WAITING: u32 = WM_APP;

thread_local! {
    static ENGINE: RefCell<Option<Engine>> = const { RefCell::new(None) };
    static TASKS: RefCell<Option<Receiver<Task>>> = const { RefCell::new(None) };
    static MISSED_CALL: Cell<bool> = const { Cell::new(false) };
}

/// Calls the engine from a system callback. Must run on the hook thread.
pub fn with_engine<T: Default>(call: impl FnOnce(&mut Engine) -> T) -> T {
    ENGINE.with(|cell| {
        // While we send keys, Windows can call back with one the user pressed meanwhile.
        let Ok(mut slot) = cell.try_borrow_mut() else {
            MISSED_CALL.set(true);
            return T::default();
        };
        let Some(engine) = slot.as_mut() else {
            return T::default();
        };
        let result = catch_unwind(AssertUnwindSafe(|| call(&mut *engine)));
        if MISSED_CALL.take() || result.is_err() {
            let _ = catch_unwind(AssertUnwindSafe(|| engine.on_caret_left()));
        }
        result.unwrap_or_default()
    })
}

#[derive(Clone)]
pub struct Remote {
    window: isize,
    tasks: Sender<Task>,
}

impl Remote {
    pub fn post(&self, task: impl FnOnce(&mut Engine) + Send + 'static) {
        if self.tasks.send(Box::new(task)).is_ok() {
            self.notify(TASKS_WAITING);
        }
    }

    fn notify(&self, message: u32) {
        let _ = unsafe { PostMessageW(Some(HWND(self.window as _)), message, WPARAM(0), LPARAM(0)) };
    }
}

pub struct EngineThread {
    remote: Remote,
    thread: Option<JoinHandle<()>>,
}

impl EngineThread {
    pub fn start(build: impl FnOnce(Remote) -> Result<Engine> + Send + 'static) -> Result<Self> {
        let (started, starting) = channel();
        let thread = std::thread::spawn(move || {
            let result = prepare(build);
            let is_running = result.is_ok();
            let _ = started.send(result.map(|(remote, focus_events)| {
                FOCUS_EVENTS.set(Some(focus_events));
                remote
            }));
            if is_running {
                run_message_loop();
            }
            ENGINE.take();
            FOCUS_EVENTS.take();
        });
        let remote = starting.recv()??;
        Ok(Self { remote, thread: Some(thread) })
    }

    pub fn remote(&self) -> &Remote {
        &self.remote
    }
}

impl Drop for EngineThread {
    fn drop(&mut self) {
        self.remote.notify(WM_CLOSE);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

thread_local! {
    static FOCUS_EVENTS: RefCell<Option<FocusEvents>> = const { RefCell::new(None) };
}

fn prepare(build: impl FnOnce(Remote) -> Result<Engine>) -> Result<(Remote, FocusEvents)> {
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) }?;
    let window = create_window()?;
    let (tasks, waiting) = channel();
    TASKS.set(Some(waiting));
    let remote = Remote { window: window.0 as isize, tasks };
    let engine = build(remote.clone())?;
    ENGINE.set(Some(engine));
    Ok((remote, FocusEvents::listen()?))
}

/// A hidden window. It is not message-only, because those do not get every power and session message.
fn create_window() -> Result<HWND> {
    let class = w!("Corrector.HookThread");
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: class,
            ..Default::default()
        });
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Corrector"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        // Both only help after sleep or unlock, so the app is still useful without them.
        let _ = RegisterSuspendResumeNotification(HANDLE(window.0), DEVICE_NOTIFY_WINDOW_HANDLE);
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        Ok(window)
    }
}

fn run_message_loop() {
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        unsafe { DispatchMessageW(&message) };
    }
}

unsafe extern "system" fn on_message(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let event = wparam.0 as u32;
    match message {
        TASKS_WAITING => {
            while let Some(task) = next_task() {
                with_engine(task);
            }
        }
        WM_POWERBROADCAST if matches!(event, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) => {
            with_engine(|engine| engine.on_wake());
        }
        WM_WTSSESSION_CHANGE if matches!(event, WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT) => {
            with_engine(|engine| engine.on_wake());
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(window) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    LRESULT(0)
}

fn next_task() -> Option<Task> {
    TASKS.with_borrow(|tasks| tasks.as_ref()?.try_recv().ok())
}

struct FocusEvents([HWINEVENTHOOK; 2]);

impl FocusEvents {
    fn listen() -> Result<Self> {
        let listen = |event| unsafe {
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            SetWinEventHook(event, event, None::<HMODULE>, Some(on_focus_event), 0, 0, flags)
        };
        let events = Self([EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_FOCUS].map(listen));
        if events.0.iter().any(|hook| hook.is_invalid()) {
            return Err("Cannot listen for focus changes.".into());
        }
        Ok(events)
    }
}

impl Drop for FocusEvents {
    fn drop(&mut self) {
        for hook in self.0 {
            let _ = unsafe { UnhookWinEvent(hook) };
        }
    }
}

unsafe extern "system" fn on_focus_event(_: HWINEVENTHOOK, _: u32, _: HWND, _: i32, _: i32, _: u32, _: u32) {
    with_engine(|engine| engine.on_focus_changed());
}
