//! Thin binary wrapper around [`taskctl::cli`].

use std::process::ExitCode;

use taskctl::cli;
use taskctl::ui::{Ui, clean};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match cli::run(args.clone()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let ui = if args.iter().any(|arg| arg == "--no-color") {
                Ui::plain()
            } else {
                Ui::detect_stderr()
            };
            eprintln!("{} {}", ui.red_bold("error:"), clean(&error.to_string()));
            if error.exit_code() == 2 {
                eprintln!("\n{}", ui.dim("try 'taskctl help'"));
            }
            ExitCode::from(error.exit_code())
        }
    }
}
