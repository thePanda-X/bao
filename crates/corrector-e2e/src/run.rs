use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayout, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC,
    MapVirtualKeyW, SendInput, VK_BACK, VK_CONTROL, VK_MENU, VK_SHIFT, VK_SPACE, VkKeyScanExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible, SetForegroundWindow,
};

use crate::process::{Job, TempDir, is_running};
use crate::scenarios::{GRAMMAR_SCENARIOS, SCENARIOS, Scenario, Then};
use crate::targets::{EdgeWindow, OwnWindow, Target};

/// A rich text box may need this long to draw keys that arrive without any delay.
const MAX_SETTLE: Duration = Duration::from_secs(4);

/// Longer than Corrector waits before it looks for a hint.
const MAX_HINT_WAIT: Duration = Duration::from_secs(4);

const USAGE: &str = "usage: nvim-qt <path to corrector.exe> <plain|rich|edge|tray> [part of a scenario name]";

pub fn main() -> Result<bool, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (exe, kind, filter) = match args.as_slice() {
        [exe, kind] => (Path::new(exe), kind.as_str(), ""),
        [exe, kind, filter] => (Path::new(exe), kind.as_str(), filter.as_str()),
        _ => return Err(USAGE.into()),
    };
    let scenarios: Vec<&Scenario> = if checks_grammar() { GRAMMAR_SCENARIOS } else { SCENARIOS }
        .iter()
        .filter(|s| s.name.to_lowercase().contains(&filter.to_lowercase()))
        .collect();
    if scenarios.is_empty() {
        return Err(format!("no scenario name contains \"{filter}\""));
    }
    if matches!(kind, "edge" | "tray") && is_running("Corrector.exe").map_err(|e| e.to_string())? {
        return Err(format!(
            "another Corrector.exe is running and would also correct the \"{kind}\" test window. Quit it and try again."
        ));
    }

    match kind {
        "plain" | "rich" => run_all(exe, Some(std::process::id()), &OwnWindow::open(kind == "rich")?, &scenarios),
        "edge" => {
            let edge = EdgeWindow::open()?;
            run_all(exe, Some(edge.process_id()), &edge, &scenarios)
        }
        "tray" if is_ignored_by_default()? => run_renamed(&args),
        "tray" => run_all(exe, None, &OwnWindow::open(false)?, &scenarios),
        _ => Err(USAGE.into()),
    }
}

fn is_ignored_by_default() -> Result<bool, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(me.file_stem().is_some_and(|name| name.eq_ignore_ascii_case("nvim-qt")))
}

/// Without --only-pid the Corrector under test ignores "nvim-qt" too, so this runs a copy with another name.
fn run_renamed(args: &[String]) -> Result<bool, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = TempDir::new().map_err(|e| e.to_string())?;
    let copy = dir.path().join("corrector-e2e.exe");
    std::fs::copy(me, &copy).map_err(|e| e.to_string())?;
    let job = Job::new().map_err(|e| e.to_string())?;
    let status = job.spawn(Command::new(copy).args(args))?.wait().map_err(|e| e.to_string())?;
    Ok(status.success())
}

fn run_all(exe: &Path, only: Option<u32>, target: &dyn Target, scenarios: &[&Scenario]) -> Result<bool, String> {
    let job = Job::new().map_err(|e| e.to_string())?;
    let mut command = Command::new(exe);
    if let Some(process) = only {
        command.args(["--only-pid", &process.to_string()]).stdout(Stdio::piped());
        if checks_grammar() {
            command.arg("--grammar");
        }
    }
    let mut app = job.spawn(&mut command)?;
    match app.stdout.take() {
        Some(output) => wait_until_ready(BufReader::new(output))?,
        None => sleep(Duration::from_secs(2)),
    }

    let result = type_all(target, app.id(), scenarios);
    let exited = app.try_wait().map_err(|e| e.to_string())?;
    let _ = app.kill();
    let _ = app.wait();
    if let Some(status) = exited {
        println!("FAIL Corrector exited early with {status}");
        return Ok(false);
    }
    result
}

fn wait_until_ready(mut output: impl BufRead + Send + 'static) -> Result<(), String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = output.read_line(&mut line);
        let _ = sender.send(line);
    });
    match receiver.recv_timeout(Duration::from_secs(10)) {
        Ok(line) if line.trim() == "ready" => Ok(()),
        Ok(line) => Err(format!("Corrector printed \"{}\" instead of \"ready\"", line.trim())),
        Err(_) => Err("Corrector did not print \"ready\" within 10 s".into()),
    }
}

fn type_all(target: &dyn Target, app: u32, scenarios: &[&Scenario]) -> Result<bool, String> {
    let window = target.window();
    for _ in 0..20 {
        if unsafe { GetForegroundWindow() } == window {
            break;
        }
        bring_to_front(window);
        sleep(Duration::from_millis(100));
    }
    // A person needs about this long to start typing in a window that just opened.
    sleep(Duration::from_secs(1));

    let mut all_passed = true;
    for scenario in scenarios {
        all_passed &= run_scenario(target, app, scenario)?;
    }
    Ok(all_passed)
}

fn run_scenario(target: &dyn Target, app: u32, scenario: &Scenario) -> Result<bool, String> {
    target.reset(scenario.password)?;
    sleep(Duration::from_millis(500));
    for c in scenario.keys.repeat(scenario.repeat).chars() {
        type_char(target.window(), c)?;
        if scenario.gap_ms > 0 {
            sleep(Duration::from_millis(scenario.gap_ms));
        }
    }
    let mut problems = Vec::new();
    match scenario.then {
        Then::Nothing => sleep(Duration::from_millis(500)),
        Then::NoHint => {
            if wait_for(MAX_HINT_WAIT, || is_hint_visible(app)) {
                problems.push("a hint appeared".into());
            }
        }
        Then::AcceptHint { unchanged } => {
            if !wait_for(MAX_HINT_WAIT, || is_hint_visible(app)) {
                problems.push("no hint appeared".into());
            }
            sleep(hint_time());
            let got = target.read(false);
            if got != unchanged {
                problems.push(format!("the text changed before the hotkey, to [{got}]"));
            }
            send(target.window(), &[down(VK_CONTROL), down(VK_SPACE), up(VK_SPACE), up(VK_CONTROL)])?;
        }
        Then::TypeOn(character) => {
            if !wait_for(MAX_HINT_WAIT, || is_hint_visible(app)) {
                problems.push("no hint appeared".into());
            }
            type_char(target.window(), character)?;
        }
    }
    if !matches!(scenario.then, Then::Nothing | Then::NoHint)
        && !wait_for(Duration::from_millis(300), || !is_hint_visible(app))
    {
        problems.push("the hint stayed".into());
    }

    let expected = scenario.expected.repeat(scenario.repeat);
    if !wait_for(MAX_SETTLE, || target.read(scenario.password) == expected) {
        problems.push(format!("want [{expected}]\n  got  [{}]", target.read(scenario.password)));
    }

    println!("{} {}", if problems.is_empty() { "PASS" } else { "FAIL" }, scenario.name);
    for problem in &problems {
        println!("  {problem}");
    }
    Ok(problems.is_empty())
}

/// Set CORRECTOR_E2E_GRAMMAR to run the scenarios that need a language model instead.
fn checks_grammar() -> bool {
    std::env::var_os("CORRECTOR_E2E_GRAMMAR").is_some()
}

/// Set CORRECTOR_E2E_HINT_MS to have time to look at the hint.
fn hint_time() -> Duration {
    let wanted = std::env::var("CORRECTOR_E2E_HINT_MS").ok().and_then(|ms| ms.parse().ok());
    Duration::from_millis(wanted.unwrap_or(200))
}

fn wait_for(longest: Duration, is_done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    loop {
        if is_done() {
            return true;
        }
        if started.elapsed() >= longest {
            return false;
        }
        sleep(Duration::from_millis(50));
    }
}

fn is_hint_visible(app: u32) -> bool {
    let class: Vec<u16> = "Corrector.Hint\0".encode_utf16().collect();
    let mut window = std::ptr::null_mut();
    loop {
        window = unsafe { FindWindowExW(std::ptr::null_mut(), window, class.as_ptr(), std::ptr::null()) };
        if window.is_null() {
            return false;
        }
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, &mut owner) };
        if owner == app && unsafe { IsWindowVisible(window) } != 0 {
            return true;
        }
    }
}

fn type_char(window: HWND, c: char) -> Result<(), String> {
    if c == '\u{8}' {
        return press(window, VK_BACK);
    }
    let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window, std::ptr::null_mut())) };
    let mut units = [0; 2];
    let units = c.encode_utf16(&mut units);
    let found = unsafe { VkKeyScanExW(units[0], layout) };
    if units.len() == 2 || found == -1 {
        let presses: Vec<INPUT> = units
            .iter()
            .flat_map(|&unit| [key(0, unit, KEYEVENTF_UNICODE), key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)])
            .collect();
        return send(window, &presses);
    }

    // The high byte says which of Shift, Ctrl and Alt the layout needs for this character.
    let held: Vec<u16> = [(0x100, VK_SHIFT), (0x200, VK_CONTROL), (0x400, VK_MENU)]
        .into_iter()
        .filter_map(|(bit, modifier)| (found & bit != 0).then_some(modifier))
        .collect();
    let mut inputs: Vec<INPUT> = held.iter().map(|&vk| down(vk)).collect();
    inputs.extend([down(found as u16 & 0xFF), up(found as u16 & 0xFF)]);
    inputs.extend(held.iter().rev().map(|&vk| up(vk)));
    send(window, &inputs)
}

pub fn press(window: HWND, vk: u16) -> Result<(), String> {
    send(window, &[down(vk), up(vk)])
}

fn send(window: HWND, inputs: &[INPUT]) -> Result<(), String> {
    if unsafe { GetForegroundWindow() } != window {
        return Err("test window lost focus".into());
    }
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() { Ok(()) } else { Err("Windows blocked the simulated keys".into()) }
}

fn down(vk: u16) -> INPUT {
    key(vk, unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) } as u16, 0)
}

fn up(vk: u16) -> INPUT {
    key(vk, unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) } as u16, KEYEVENTF_KEYUP)
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    let ki = KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

fn bring_to_front(window: HWND) {
    unsafe {
        let me = GetCurrentThreadId();
        let front = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        AttachThreadInput(me, front, 1);
        SetForegroundWindow(window);
        AttachThreadInput(me, front, 0);
    }
}
