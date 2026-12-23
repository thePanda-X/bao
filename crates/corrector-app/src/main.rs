#![windows_subsystem = "windows"]

mod engine;
mod guard;
mod hotkey;
mod icon;
mod platform;
mod preview;
mod proofreader;
mod settings;
mod tray;
mod typing;
mod worker;

use std::process::ExitCode;

use engine::Engine;
use platform::{EngineThread, Process};
use settings::Settings;

type Result<T, E = Box<dyn std::error::Error + Send + Sync>> = std::result::Result<T, E>;

fn main() -> ExitCode {
    // The usual report includes the panic message, which could contain typed text.
    std::panic::set_hook(Box::new(|info| {
        if let Some(place) = info.location() {
            eprintln!("Internal error at {place}");
        }
    }));

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => tray::run(),
        ["--only-pid", process] if process.parse::<u32>().is_ok() => {
            run_for_one_process(process.parse().unwrap(), false)
        }
        ["--only-pid", process, "--grammar"] if process.parse::<u32>().is_ok() => {
            run_for_one_process(process.parse().unwrap(), true)
        }
        _ => {
            eprintln!("Usage: corrector [--only-pid <pid> [--grammar]]");
            ExitCode::from(2)
        }
    }
}

/// For automated tests. Prints "ready" once the hooks are in, and exits with the target process.
fn run_for_one_process(id: u32, check_grammar: bool) -> ExitCode {
    let Some(target) = Process::open(id) else {
        eprintln!("No such process.");
        return ExitCode::from(2);
    };
    let settings = Settings { check_grammar, ..Settings::default() };
    let started = EngineThread::start(move |remote| Engine::new(remote, &settings, Some(id), |_| {}));
    let _engine = match started {
        Ok(engine) => engine,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    println!("ready");
    target.wait();
    ExitCode::SUCCESS
}
