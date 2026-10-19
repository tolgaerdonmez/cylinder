//! `cy`: the cylinder command-line interface.

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(cylinder::cli::main())
}
