//! `cy-hub`: carries approval requests and decisions between boxes and the approver apps.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use cylinder_approval::PublicKey;
use cylinder_hub::serve::{DEFAULT_LISTEN, Local, Options, start};
use cylinder_hub::{apns, dev, local};

#[derive(Debug, Parser)]
#[command(
    name = "cy-hub",
    version,
    about = "Carries approval requests and decisions between boxes and the approver apps"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run the hub
    Serve(Serve),
    /// Play a box or a device with software keys, to try and test the hub and the apps
    Dev {
        #[command(subcommand)]
        what: Dev,
    },
}

#[derive(Debug, Args)]
struct Serve {
    /// The loopback address to listen on; port 0 picks a free one
    #[arg(long, default_value = DEFAULT_LISTEN)]
    listen: SocketAddr,
    /// Serve the same API on this Unix socket too
    #[arg(long)]
    socket: Option<PathBuf>,
    /// The hub's own folder [default: $XDG_STATE_HOME/cylinder-hub or ~/.local/state/cylinder-hub]
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Pin this owner key (`ed25519:…`) instead of the first roster's
    #[arg(long)]
    owner_key: Option<String>,
    /// The name of the box this hub runs next to; its sync is started when something waits for it
    #[arg(long)]
    local_box: Option<String>,
    /// The `cy` that syncs the local box [default: the one next to cy-hub, else from PATH]
    #[arg(long, requires = "local_box")]
    cy: Option<PathBuf>,
    /// Run this with `sh -c` for each new pending request, with a JSON object on its input
    #[arg(long)]
    on_pending: Option<String>,
    /// The ten characters of the Apple team, to push to iPhones; needs one of the two keys
    #[arg(long, value_name = "TEAM")]
    push_team: Option<String>,
    /// Apple's `AuthKey_<key id>.p8` for an app with development signing; readable only by you
    #[arg(long, value_name = "FILE", requires = "push_team")]
    push_sandbox_key: Option<PathBuf>,
    /// The same for an app with distribution signing; may be the same file if Apple made it for both
    #[arg(long, value_name = "FILE", requires = "push_team")]
    push_production_key: Option<PathBuf>,
    /// Tests: send pushes to `cy-hub dev apns` at this loopback address and never to Apple
    #[arg(long, value_name = "URL", requires = "push_team")]
    push_server: Option<String>,
    /// Development: needs its own --dir and never runs `cy`
    #[arg(long, requires = "dir", conflicts_with = "local_box")]
    dev: bool,
}

#[derive(Debug, Subcommand)]
enum Dev {
    /// Play the owner's Mac and its boxes
    Box {
        /// A throwaway folder; it holds private keys in clear
        #[arg(long)]
        dir: PathBuf,
        #[command(subcommand)]
        command: dev::box_::Command,
    },
    /// Play an approver device
    Device {
        /// A throwaway folder; it holds private keys in clear
        #[arg(long)]
        dir: PathBuf,
        #[command(subcommand)]
        command: dev::device::Command,
    },
    /// Play Apple's push service: makes a key, checks each push as Apple does and prints it
    Apns {
        /// A throwaway folder for the made-up key
        #[arg(long)]
        dir: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    // Everything this program makes is for its own user only.
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077));
    let result = match Cli::parse().command {
        Command::Serve(args) => serve(args).await,
        Command::Dev {
            what: Dev::Box { dir, command },
        } => dev::box_::run(&dir, command).await,
        Command::Dev {
            what: Dev::Device { dir, command },
        } => dev::device::run(&dir, command).await,
        Command::Dev {
            what: Dev::Apns { dir },
        } => dev::apns::run(&dir).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cy-hub: {e}");
            ExitCode::FAILURE
        }
    }
}

fn default_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    var("XDG_STATE_HOME")
        .filter(|p| p.is_absolute())
        .or_else(|| var("HOME").map(|h| h.join(".local/state")))
        .map(|p| p.join("cylinder-hub"))
}

async fn serve(args: Serve) -> Result<(), String> {
    let dir = args
        .dir
        .or_else(default_dir)
        .ok_or("give a folder with --dir")?;
    let mut options = Options::new(&dir);
    options.listen = Some(args.listen);
    options.socket = args.socket;
    options.owner_key = args
        .owner_key
        .map(|k| PublicKey::parse(&k).map_err(|e| format!("--owner-key: {e}")))
        .transpose()?;
    options.local = args.local_box.map(|name| Local {
        name,
        program: args.cy.unwrap_or_else(local::default_program),
    });
    options.on_pending = args.on_pending;
    options.push = args.push_team.map(|team| apns::Config {
        team,
        sandbox: args.push_sandbox_key,
        production: args.push_production_key,
        server: args.push_server,
    });
    let mut running = start(options).await?;
    println!("cy-hub serves {}", running.url());
    if let Some(path) = &running.hub.options.socket {
        println!("cy-hub serves unix:{}", path.display());
    }
    if args.dev {
        println!(
            "next: cy-hub dev box --dir <another folder> init --hub {}",
            running.url()
        );
    }
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|e| e.to_string())?;
    tokio::select! {
        () = running.stopped() => Err("a part of the hub stopped".to_owned()),
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = term.recv() => Ok(()),
    }
}
