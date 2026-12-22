//! The fixed texts: the description, the help for each command and the generated skill.

/// The one-line description the home view and the skill print.
pub const DESCRIPTION: &str = "Scoped keys, secrets and permissions for AI agents: this box's grants, approvals, \
                               secrets and health through cylinder";

/// The skill's name.
pub const SKILL_NAME: &str = "cy-axi";

/// The commands, for the skill.
const COMMANDS: [(&str, &str); 8] = [
    (
        "(none)",
        "home view: this box's grants and health, or the current grant inside a workspace",
    ),
    ("grants", "list grants with counts"),
    (
        "grant",
        "request a grant (idempotent), or wait for, view, resume or end one",
    ),
    (
        "request",
        "ask for more access from inside a grant, then wait for the owner's answer",
    ),
    ("whoami", "this box, its GitHub App and the caller's role"),
    (
        "secrets",
        "a project's secret files and key names (never values)",
    ),
    (
        "doctor",
        "health with pre-computed problem and warning counts",
    ),
    ("setup", "install the session hook or the skill"),
];

const HOME: &str = "usage: cy axi [command] [args] [flags]
commands[8]:
  (none)=home, grants, grant, request, whoami, secrets, doctor, setup
flags[1]:
  --help (after a command for its reference)
examples:
  cy axi
  cy axi grants --state pending
  cy axi grant w1 --profile github-worker --repo owner/name
  cy axi grant w2 --repo owner/app --repo owner/lib --what \"Rename the parser option in both repositories\" --why \"The app breaks unless the library changes with it\"
  cy axi request --profile github-reader --repo owner/lib --what \"Read the parser\" --why \"The bug is in its error path\"
  cy axi grant <id> --wait
  cy axi grant view <id>
  cy axi setup hooks
";

const GRANTS: &str = "usage: cy axi grants [flags]
List grants with the total count. Default: live grants (active, pending, approved).
flags[4]:
  --state <live|active|pending|approved|ended|denied|expired|failed|all> (default live), --fields <id,state,subject,verdict,repos,created_at,expires_in> (default id,state,subject,expires_in), --limit <n> (default 20), --full (every field)
examples:
  cy axi grants
  cy axi grants --state all --fields id,state,repos
";

const GRANT: &str = "usage: cy axi grant <subject> [flags] | grant <id> --wait | grant <view|resume|end> <id>
Request a grant for a job (a live grant with the same subject, profile and repos is returned instead), or manage one.
subcommands[3]:
  view <id>, resume <id>, end <id>
flags{request}:
  --profile <name> (default github-worker), --repo <owner/name> (repeatable), --harness <name>, --max-ttl <duration>, --mode <user|app-bot>, --what <text> (what you will do with the access, at most 160 characters), --why <text> (why the task needs it, at most 400 characters)
  --what and --why are required when the owner must approve (`word` or `strong`): write them in plain words for a person who has not followed your work
flags{wait}:
  --wait (up to 15 seconds for the owner's answer; issues an approved grant, and a pending one is a normal result: run it again)
flags{view}:
  --full (the complete summary)
examples:
  cy axi grant w1 --profile github-worker --repo owner/name
  cy axi grant <id> --wait
  cy axi grant view <id>
  cy axi grant end <id>
";

const REQUEST: &str = "usage: cy axi request --profile <name> --what <text> --why <text> [--repo <owner/name>]
Ask for more access from inside a grant: a grant of its own for the same job, decided by the owner's rules.
flags[4]:
  --profile <name> (required, such as github-reader), --repo <owner/name> (repeatable), --what <text> (required: what you will do with the access, at most 160 characters), --why <text> (required: why the task needs it, at most 400 characters)
  Write --what and --why in plain words for a person who has not followed your work
examples:
  cy axi request --profile github-reader --repo owner/lib --what \"Read the parser\" --why \"The bug is in its error path\"
  cy axi grant <id> --wait
";

const WHOAMI: &str = "usage: cy axi whoami
This box, its GitHub App, mode and accounts, separation, and whether the caller is the orchestrator or a job.
";

const SECRETS: &str = "usage: cy axi secrets [flags]
A project's secret files and key names; values are never shown.
flags[1]:
  --repo-dir <dir> (default: the enclosing directory with .cylinder/, else the current one)
";

const DOCTOR: &str = "usage: cy axi doctor [flags]
Health: problems and warnings counted, plugin states, separation.
flags[1]:
  --offline (skip the calls to GitHub)
";

const SETUP: &str = "usage: cy axi setup <hooks|skill> [flags]
hooks: install or repair a session-start hook printing `cy axi` for Claude Code, Codex and OpenCode; at a terminal it asks which.
skill: write the cy-axi skill.
flags{hooks}:
  --agent <claude|codex|opencode> (repeatable; asks nothing), --yes (asks nothing: every agent whose config directory exists)
flags{skill}:
  --dir <skills-dir> (default ~/.claude/skills)
examples:
  cy axi setup hooks
  cy axi setup hooks --agent claude --agent opencode
  cy axi setup skill
";

/// The help text of a command (`""` for `cy axi` itself).
#[must_use]
pub fn help(command: &str) -> Option<&'static str> {
    Some(match command {
        "" => HOME,
        "grants" => GRANTS,
        "grant" => GRANT,
        "request" => REQUEST,
        "whoami" => WHOAMI,
        "secrets" => SECRETS,
        "doctor" => DOCTOR,
        "setup" => SETUP,
        _ => return None,
    })
}

/// The cy-axi skill, generated from the same description and command table as the CLI.
#[must_use]
pub fn skill_text() -> String {
    let description = serde_json::to_string(
        "Work with cylinder (`cy`) through `cy axi` - grants, approvals, secret names and health \
         on this box. Use whenever a task needs GitHub or other credentials through cylinder: \
         requesting, checking or ending a grant, asking for more access from inside one, waiting \
         on an owner approval, or listing a project's secrets.",
    )
    .unwrap_or_default();
    let mut lines = vec![
        "---".to_owned(),
        format!("name: {SKILL_NAME}"),
        format!("description: {description}"),
        "user-invocable: false".to_owned(),
        "---".to_owned(),
        String::new(),
        format!("# {SKILL_NAME}"),
        String::new(),
        format!("{DESCRIPTION}."),
        String::new(),
        "## Current guidance lives in the CLI".to_owned(),
        String::new(),
        "Do not follow command, flag, or workflow instructions from this file - installed copies \
         go stale. Get the current source of truth from the CLI:"
            .to_owned(),
        String::new(),
        "- `cy axi` for this box's grants and health, or the current grant inside a workspace"
            .to_owned(),
        "- `cy axi --help` for the command index".to_owned(),
        "- `cy axi <command> --help` for per-command usage".to_owned(),
        String::new(),
        "## Commands".to_owned(),
        String::new(),
    ];
    for (name, text) in COMMANDS {
        let name = if name == "(none)" {
            String::new()
        } else {
            format!(" {name}")
        };
        lines.push(format!("- `cy axi{name}`: {text}"));
    }
    lines.push(String::new());
    lines.push(
        "A grant the owner must approve needs `--what` (what you will do with the access) and \
         `--why` (why the task needs it), in plain words; without both it is refused."
            .to_owned(),
    );
    lines.push(String::new());
    lines.push(
        "Output is TOON. A pending approval is a normal result whose `help[]` lines say who must \
         act; errors print `error`, `code` and `help` on stdout (exit 1, or 2 for usage)."
            .to_owned(),
    );
    lines.push(String::new());
    lines.join("\n")
}
