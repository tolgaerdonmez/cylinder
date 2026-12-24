//! `cy-priv`: cylinder's privileged entry point, run by sudo as the `cylinder` user with no
//! arguments and one JSON request on stdin (see `cylinder::privileged`).

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

use std::process::ExitCode;

fn main() -> ExitCode {
    ExitCode::from(cylinder::privileged::server::main())
}
