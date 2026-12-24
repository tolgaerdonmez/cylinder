//! The `cy-axi` plugin binary.
//!
//! - `cy-axi` serves the cylinder plugin protocol on stdin and stdout; `cy` starts it.
//! - `cy-axi bundle <dir>` writes an installable plugin directory: the manifest, this binary, the
//!   skill and the TOON notice. Install it with `cy plugin add <dir>`.

#![warn(clippy::unwrap_used, clippy::panic, clippy::iter_over_hash_type)]

use std::path::Path;

use cylinder_axi::{Ctx, MANIFEST, TOON_LICENSE, Vars, run, skill_text};
use cylinder_plugin_sdk::protocol::CommandRunResult;
use cylinder_plugin_sdk::serve::Plugin;

const USAGE: &str = "usage: cy-axi                 serve the plugin protocol (cy starts it)
       cy-axi bundle <dir>    write an installable plugin directory for `cy plugin add <dir>`";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => serve(),
        [command, dir] if command == "bundle" => match bundle(Path::new(dir)) {
            Ok(()) => println!("{dir}\nInstall it with: cy plugin add {dir}"),
            Err(e) => {
                eprintln!("cy-axi bundle: {e}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn serve() -> ! {
    Plugin::new()
        .command("axi", |ctx, args| {
            let env: Vars = std::env::vars_os()
                .map(|(k, v)| {
                    (
                        k.to_string_lossy().into_owned(),
                        v.to_string_lossy().into_owned(),
                    )
                })
                .collect();
            let (exit, output) = run(&args, &Ctx::new(ctx.config(), env));
            Ok(CommandRunResult { exit, output })
        })
        .serve()
}

/// Writes the plugin directory `dir` (which must be new or empty).
fn bundle(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(dir)?;
    if std::fs::read_dir(dir)?.next().is_some() {
        return Err(std::io::Error::other(format!(
            "{} is not empty",
            dir.display()
        )));
    }
    std::fs::write(dir.join("cylinder-plugin.toml"), MANIFEST)?;
    std::fs::write(dir.join("LICENSE-toon"), TOON_LICENSE)?;
    let skill = dir.join("skills/cy-axi/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap_or(dir))?;
    std::fs::write(skill, skill_text())?;
    let exe = dir.join("cy-axi");
    std::fs::copy(std::env::current_exe()?, &exe)?;
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))
}
