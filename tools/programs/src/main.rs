use std::{path::PathBuf, process::ExitCode};

use clap::Parser;

/// Checks that programs for Windows need no C runtime that it may lack.
#[derive(Parser)]
struct Arguments {
    #[arg(required = true)]
    programs: Vec<PathBuf>,
}

fn main() -> ExitCode {
    let mut exit_code = ExitCode::SUCCESS;
    for program in Arguments::parse().programs {
        match lustrum_programs::check_c_runtime(&program) {
            Ok(()) => println!("{} needs no C runtime", program.display()),
            Err(error) => {
                eprintln!("{error}");
                exit_code = ExitCode::FAILURE;
            }
        }
    }
    exit_code
}
