//! `cy`: the cylinder command-line interface.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(cylinder::cli::main())
}
