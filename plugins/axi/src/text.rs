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
        "ask for more access from inside a grant, then wait for the answer",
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
  --what and --why are required when the grant needs an approval (`word`: an orchestrator, `strong`: the owner): write them in plain words for a person who has not followed your work
flags{wait}:
  --wait (up to 15 seconds for an answer; issues an approved grant, and a pending one is a normal result: run it again)
flags{view}:
  --full (the complete summary)
examples:
  cy axi grant w1 --profile github-worker --repo owner/name
  cy axi grant <id> --wait
  cy axi grant view <id>
  cy axi grant end <id>
";

const REQUEST: &str = "usage: cy axi request --profile <name> --what <text> --why <text> [--repo <owner/name>] [-- <command>]
Ask for more access from inside a grant: a grant of its own for the same job, decided by the owner's rules.
flags[4]:
  --profile <name> (required, such as github-reader), --repo <owner/name> (repeatable), --what <text> (required: what you will do with the access, at most 160 characters), --why <text> (required: why the task needs it, at most 400 characters)
  Write --what and --why in plain words for a person who has not followed your work
  -- <command>: name it when one command needs the access, such as a push; leave it out when you need the access for the rest of the job
scopes[2]{chosen by whoever approves}:
  once (the default): one `cy run --grant <id>`, which starts the command you named; tokens only while it runs, at most an hour
  job: until your job ends; git and gh in your own workspace then reach it, nothing else to do
examples:
  cy axi request --profile github-reader --repo owner/lib --what \"Read the parser\" --why \"The bug is in its error path\"
  cy axi request --profile github-worker --repo owner/lib --what \"Push the fix\" --why \"The app needs it\" -- git push origin fix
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
#[expect(clippy::too_many_lines, reason = "one text")]
pub fn skill_text() -> String {
    let description = serde_json::to_string(
        "Work with cylinder (`cy`) through `cy axi` - grants, approvals, secret names and health \
         on this box. Use whenever a task needs GitHub or other credentials through cylinder: \
         requesting, checking or ending a grant, asking for more access from inside one, waiting \
         on an approval, or listing a project's secrets.",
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
        "A grant that needs an approval needs `--what` (what you will do with the access) and \
         `--why` (why the task needs it), in plain words; without both it is refused."
            .to_owned(),
    );
    lines.push(String::new());
    lines.push("## Who approves".to_owned());
    lines.push(String::new());
    lines.extend(
        [
            "- `word`: the orchestrator decides, in its own name: `cy approve <id> --reason \
             \"<why>\"` or `cy deny <id> --reason \"<why>\"`. The reason is stored and shown as the \
             orchestrator's. Give your own reason, and never present it as the owner's yes.",
            "- `strong`: only the owner decides, on a paired device or with `cy approve <id>` at \
             the box. No reason approves it; do not run `cy approve` for the owner.",
            "- A job approves and denies nothing.",
            "- An approval can be for a part: `cy approve <id> --only <capability>` (repeatable) \
             allows what it names and refuses the rest.",
        ]
        .map(str::to_owned),
    );
    lines.push(String::new());
    lines.push("## When only a part was approved".to_owned());
    lines.push(String::new());
    lines.extend(
        [
            "- `capabilities` of the grant is what you got, `refused` what you did not get, `note` \
             why. Plan with what you got; what was refused does not work, whatever you try.",
            "- Go on without it if you can. If the task cannot be done without it, ask again with \
             the call in `help[]` and say in `--why` what it is needed for. Do not repeat the same \
             reason.",
            "- When GitHub access was refused, `mode` is `app-bot`: pushes and pull requests come \
             from the box's App.",
        ]
        .map(str::to_owned),
    );
    lines.push(String::new());
    lines.push("## More access from inside a grant".to_owned());
    lines.push(String::new());
    lines.extend(
        [
            "- Name the command (`cy axi request ... -- <command>`) when one command needs the \
             access, such as a push. Leave it out when you need the access again and again.",
            "- Whoever approves picks how far it goes. `once`, the default: one `cy run --grant \
             <id>`, which starts the command you named; tokens only while it runs, for an hour at \
             most. `job`: until your job ends, through the workspace you already have.",
            "- `scope` and `help[]` of the approved grant say which one you got and what to run.",
            "- `plugins` of a grant lists access to other systems that an installed plugin gives, \
             and how to use it. It is only there inside `cy run --grant <id> -- <command>`: read \
             the variable it names in that command, and never print it or keep it.",
        ]
        .map(str::to_owned),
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
