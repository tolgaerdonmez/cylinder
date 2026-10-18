//! `cy`: the cylinder command-line interface.

use clap::Parser;

/// Scoped keys, secrets and permissions for AI agents.
#[derive(Debug, Parser)]
#[command(name = "cy", version, about)]
struct Cli {}

fn main() {
    let _cli = Cli::parse();
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }
}
