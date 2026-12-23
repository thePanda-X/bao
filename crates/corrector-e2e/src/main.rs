//! Usage: nvim-qt <path to corrector.exe> <plain|rich|edge|tray> [part of a scenario name]
//!
//! Types real keys into its own window (or a private Edge window) with Corrector limited to that
//! process. "tray" runs Corrector the normal way instead. It checks the focus before every key and
//! aborts if the test window is no longer in front.

#[cfg(windows)]
mod process;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod scenarios;
#[cfg(windows)]
mod targets;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match run::main() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(message) => {
            println!("ABORT {message}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("The live typing test runs on Windows only.");
    std::process::ExitCode::FAILURE
}
