use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

use cinder::cli::{self, Action};

fn main() -> ExitCode {
    let started = Instant::now();
    let args = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned());
    let result = match cli::parse(args) {
        Ok(Action::Run(options)) => cinder::app::run(options, started).map_err(|e| e.to_string()),
        Ok(Action::Help) => return print(cli::HELP),
        Ok(Action::Version) => return print(&format!("cinder {}\n", cinder::VERSION)),
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cinder: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Unlike `print!`, doesn't panic if the reader has gone away.
fn print(text: &str) -> ExitCode {
    let _ = std::io::stdout().write_all(text.as_bytes());
    ExitCode::SUCCESS
}
