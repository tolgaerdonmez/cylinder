//! The home view, `grants`, `grant`, `request`, `whoami`, `doctor` and `secrets`.

use std::path::{Path, PathBuf};

use crate::cli::{AxiError, Ctx, Flag, Result, parse, usage};
use crate::cy::Cy;
use crate::node::Node;
use crate::time::{expires_in, now, parse_time};

const LIVE: [&str; 3] = ["active", "pending", "approved"];
const STATES: [&str; 9] = [
    "live", "active", "pending", "approved", "ended", "denied", "expired", "failed", "all",
];
const FIELDS: [&str; 7] = [
    "id",
    "state",
    "subject",
    "verdict",
    "repos",
    "created_at",
    "expires_in",
];
const DEFAULT_FIELDS: [&str; 4] = ["id", "state", "subject", "expires_in"];
const DEFAULT_LIMIT: i64 = 20;
const SUMMARY_LIMIT: usize = 300;
/// How long one `--wait` waits. `cy` gives a plugin command 30 seconds, and issuing an approved
/// grant takes a few of them.
const WAIT: &str = "15s";
const REQUEST_HINT: &str =
    "Run `cy axi grant <subject> --profile github-worker --repo <owner/name>`";

fn is_live(g: &Node) -> bool {
    g.str("state").is_some_and(|s| LIVE.contains(&s))
}

fn expires(g: &Node) -> Option<String> {
    expires_in(g.str("expires_at"), now())
}

fn grant_list(cy: &Cy) -> Result<Vec<Node>> {
    Ok(cy.run(&["grant", "list"])?.1.items("grants").to_vec())
}

fn grant_show(cy: &Cy, id: &str) -> Result<Node> {
    Ok(cy.run(&["grant", "show", id])?.1)
}

fn id_of(g: &Node) -> String {
    Node::text(g.get("grant"))
}

/// How to wait for an answer to the grant `id`.
fn wait_help(id: &str) -> String {
    format!(
        "Run `cy axi grant {id} --wait` to wait {WAIT} for an answer (again if it is still \
         pending), or `cy grant wait {id} --timeout 10m` to wait longer"
    )
}

/// The `help[]` lines for a grant in its state; `job` when the caller is in a
/// grant, and so may decide nothing.
fn grant_help(g: &Node, job: bool) -> Vec<String> {
    let id = id_of(g);
    match (g.str("state"), g.str("needs")) {
        (Some("pending"), Some("word")) if job => vec![
            wait_help(&id),
            format!("Tell your orchestrator: grant {id} waits for its decision"),
        ],
        (Some("pending"), Some("word")) => {
            let mut help = vec![
                "You decide this one, in your own name: check the summary and what the requester \
                 says"
                    .to_owned(),
                format!(
                    "Run `cy approve {id} --reason \"<why>\"`, then `cy axi grant resume {id}`"
                ),
                format!("Or refuse it with `cy deny {id} --reason \"<why>\"`"),
            ];
            if g.str("requester") == Some("job") {
                help.push(
                    "A running job asked: your approval is for one run; add `--scope job` to let \
                     it last until the job ends"
                        .to_owned(),
                );
            }
            if g.has("partial") {
                help.push(
                    "Allow only what the task needs with `--only <capability>` (repeatable, before \
                     `--reason`); the rest is refused and the requester is told"
                        .to_owned(),
                );
            }
            help
        }
        (Some("pending"), _) => vec![
            wait_help(&id),
            format!(
                "Only the owner approves this: on a paired device or with `cy approve {id}`; if \
                 nobody answers, tell your orchestrator"
            ),
        ],
        (Some("approved"), _) => vec![format!("Run `cy axi grant resume {id}` to issue it")],
        // How to use what a job asked for depends on its scope, and `cy` says it.
        (Some("active"), _) if g.has("scope") && g.has("help") => Node::text(g.get("help"))
            .lines()
            .map(str::to_owned)
            .collect(),
        (Some("active"), _) => {
            let mut help = vec![
                format!("Run `cy run --grant {id} -- <command>` to work with it"),
                format!("Run `cy axi grant end {id}` when the job is done"),
            ];
            // Only a part was approved: `cy` says how to ask again.
            if g.has("refused") {
                help.extend(g.str("help").map(str::to_owned));
            }
            help
        }
        _ => vec!["Run `cy axi grants` for live grants".to_owned()],
    }
}

/// What plugins stand behind: the words, which `cy` marks as the plugin's, and how to use each one
/// once it is issued.
fn plugin_lines(g: &Node) -> Node {
    let issued = matches!(g.str("state"), Some("approved" | "active"));
    let lines = g.items("plugins").iter().map(|p| {
        let part = |key: &str| p.str(key).unwrap_or_default().to_owned();
        let mut line = Node::object([
            ("capability", Node::Str(part("capability"))),
            ("text", Node::Str(part("text"))),
        ]);
        if issued {
            line.set("use", part("usage"));
        }
        line
    });
    Node::List(lines.collect())
}

/// The grant object for `grant view`, request results and the workspace home view.
pub fn grant_view(g: &Node, full: bool) -> Node {
    let mut view = Node::map();
    for key in [
        "id",
        "state",
        "subject",
        "profile",
        "verdict",
        "requester",
        "capabilities",
        "plugins",
        "refused",
        "repos",
        "mode",
        "box",
        "needs",
        "scope",
        "command",
        "pending_until",
        "expires_in",
        "expires_at",
        "max_expires_at",
        "workspace",
        "env",
        "decided_by",
        "note",
        "error",
    ] {
        let value = match key {
            "id" => g.get("grant").cloned(),
            "expires_in" => expires(g).map(Node::Str),
            "plugins" => Some(plugin_lines(g)),
            "decided_by" | "note" | "scope" | "command" => {
                g.get(key).filter(|v| v.truthy()).cloned()
            }
            _ => g.get(key).cloned(),
        };
        if let Some(value) = value
            && !matches!(&value, Node::List(items) if items.is_empty())
        {
            view.set(key, value);
        }
    }
    let mut out = Node::object([("grant", view)]);
    if let Some(summary) = g.str("summary").filter(|s| !s.is_empty()) {
        let total = summary.chars().count();
        let summary = if !full && total > SUMMARY_LIMIT {
            let head: String = summary.chars().take(SUMMARY_LIMIT).collect();
            format!(
                "{head}... (truncated, {total} chars total - use --full to see the complete summary)"
            )
        } else {
            summary.to_owned()
        };
        out.set("summary", summary);
    }
    if let Some(warnings) = g.get("warnings").filter(|w| w.truthy()) {
        out.set("warnings", warnings);
    }
    out
}

/// Whether the caller works inside a grant.
fn in_job(ctx: &Ctx) -> bool {
    ctx.env.get("CYLINDER_GRANT").is_some_and(|g| !g.is_empty())
}

/// A request, resume or show result: pending is a result, denied and failed are errors.
fn outcome(ctx: &Ctx, g: &Node, existing: Option<bool>) -> Result<Node> {
    let id = id_of(g);
    match g.str("state") {
        Some("denied") => {
            let reason = g
                .str("error")
                .filter(|e| !e.is_empty())
                .map(|e| format!(": {e}"));
            if reason.is_none() {
                let who = if g.str("decided_by") == Some("orchestrator") {
                    "orchestrator"
                } else {
                    "owner"
                };
                let note = g.str("note").map(|n| format!("; {who} says: {n}"));
                return Err(AxiError::new(
                    format!("the {who} denied grant {id}{}", note.unwrap_or_default()),
                    "denied",
                )
                .help(vec![
                    "Do not ask for the same access again; go on without it, or say in your \
                     result what you could not do"
                        .to_owned(),
                ]));
            }
            if let (Some("plugin"), Some(code)) = (g.str("decided_by"), g.str("code")) {
                // cy's text names each plugin and, for a broken one, the owner's command.
                let help = if code == "grant.plugin_failed" {
                    "Tell the owner: the plugin has to work, or the owner turns it off; until then \
                     every new request on this box is refused"
                } else {
                    "Do not ask for the same access again right away; the plugin's reason says what \
                     it minds"
                };
                return Err(AxiError::new(
                    format!("grant {id} is denied{}", reason.unwrap_or_default()),
                    code,
                )
                .help(vec![help.to_owned()]));
            }
            return Err(AxiError::new(
                format!("grant {id} is denied{}", reason.unwrap_or_default()),
                "denied",
            )
            .help(vec![
                "Run `cy policy check <capability>` to see which rule decides it".to_owned(),
            ]));
        }
        Some("failed") => {
            let reason = g
                .str("error")
                .filter(|e| !e.is_empty())
                .unwrap_or("issuing was rolled back");
            return Err(
                AxiError::new(format!("grant {id} failed: {reason}"), "grant.failed").help(vec![
                    "Run `cy axi doctor` for health".to_owned(),
                    "Request it again with `cy axi grant <subject> ...`".to_owned(),
                ]),
            );
        }
        _ => {}
    }
    let view = grant_view(g, false);
    let mut out = match existing {
        Some(existing) => Node::object([("existing", existing.into())]),
        None => Node::map(),
    };
    if let (Node::Map(out), Node::Map(view)) = (&mut out, view) {
        out.extend(view);
    }
    out.set("help", grant_help(g, in_job(ctx)));
    Ok(out)
}

fn sorted_repos(g: &Node) -> Vec<String> {
    let mut repos: Vec<String> = g
        .items("repos")
        .iter()
        .map(|r| Node::text(Some(r)))
        .collect();
    repos.sort();
    repos.dedup();
    repos
}

/// `cy axi request`: a job asks for a grant of its own. What a job may ask for, and how often,
/// is for `cy` to decide; its refusals are passed on.
pub fn request(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let flags = [
        Flag::value("--profile"),
        Flag::repeated("--repo"),
        Flag::value("--what"),
        Flag::value("--why"),
    ];
    let split = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let (args, command) = args.split_at(split);
    let (opts, _) = parse("request", args, &flags, (0, Some(0)))?;
    let needed = |flag: &str| {
        opts.one(flag)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| usage("request", format!("cy axi request needs {flag}")))
    };
    let (profile, what, why) = (needed("--profile")?, needed("--what")?, needed("--why")?);
    let Some(parent) = ctx.env.get("CYLINDER_GRANT").filter(|g| !g.is_empty()) else {
        return Err(AxiError::new(
            "cy axi request asks for more access from inside a grant, and this is not in one",
            "request.no_grant",
        )
        .help(vec![format!("{REQUEST_HINT} to request a grant for a job")]));
    };
    let cy = ctx.cy()?;
    // The new grant is for the same job.
    let subject = Node::text(grant_show(cy, parent)?.get("subject"));
    let mut call = vec!["grant", subject.as_str(), "--profile", profile];
    for repo in opts.all("--repo") {
        call.extend(["--repo", repo.as_str()]);
    }
    call.extend(["--what", what, "--why", why]);
    // With its `--`; which command may be named is for `cy` to say.
    call.extend(command.iter().map(String::as_str));
    let (_, g) = cy.run(&call)?;
    outcome(ctx, &g, None)
}

pub fn grant(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let cy = ctx.cy();
    if args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--wait")
    {
        let (_, pos) = parse("grant", args, &[Flag::switch("--wait")], (1, Some(1)))?;
        let (_, g) = cy?.run(&["grant", "wait", &pos[0], "--timeout", WAIT])?;
        return outcome(ctx, &g, None);
    }
    match args.first().map(String::as_str) {
        Some("view" | "show") => {
            let (opts, pos) = parse(
                "grant view",
                &args[1..],
                &[Flag::switch("--full")],
                (1, Some(1)),
            )?;
            let g = grant_show(cy?, &pos[0])?;
            let mut out = grant_view(&g, opts.has("--full"));
            out.set("help", grant_help(&g, in_job(ctx)));
            return Ok(out);
        }
        Some("resume") => {
            let (_, pos) = parse("grant resume", &args[1..], &[], (1, Some(1)))?;
            let (_, g) = cy?.run(&["grant", "resume", &pos[0]])?;
            return outcome(ctx, &g, None);
        }
        Some("end") => {
            let (_, pos) = parse("grant end", &args[1..], &[], (1, Some(1)))?;
            let (_, r) = cy?.run(&["grant", "end", &pos[0]])?;
            let mut out = Node::object([(
                "grant",
                Node::object([
                    ("id", r.get("grant").into()),
                    ("state", r.get("state").into()),
                    ("ended", r.get("ended").into()),
                ]),
            )]);
            if let Some(pushed) = r.get("pushed").filter(|p| p.truthy()) {
                out.set("pushed", pushed.len());
            }
            out.set(
                "help",
                vec!["Run `cy axi grants` for live grants".to_owned()],
            );
            return Ok(out);
        }
        Some("list") => return grants(ctx, &args[1..]),
        _ => {}
    }
    let flags = [
        Flag::value("--profile"),
        Flag::repeated("--repo"),
        Flag::value("--harness"),
        Flag::value("--max-ttl"),
        Flag::value("--mode"),
        Flag::value("--what"),
        Flag::value("--why"),
    ];
    let (opts, pos) = parse("grant", args, &flags, (1, Some(1)))?;
    let cy = cy?;
    let subject = pos[0].as_str();
    let profile = opts.one("--profile").unwrap_or("github-worker");
    let mut repos = opts.all("--repo").to_vec();
    repos.sort();
    repos.dedup();
    for g in grant_list(cy)? {
        if g.str("subject") == Some(subject)
            && is_live(&g)
            && sorted_repos(&g).iter().all(|r| repos.contains(r))
        {
            let full = grant_show(cy, &id_of(&g))?;
            if full.str("profile") == Some(profile) && asked_repos(&full) == repos {
                return outcome(ctx, &full, Some(true));
            }
        }
    }
    let mut call = vec!["grant", subject, "--profile", profile];
    for repo in &repos {
        call.extend(["--repo", repo.as_str()]);
    }
    for flag in ["--harness", "--max-ttl", "--mode", "--what", "--why"] {
        if let Some(value) = opts.one(flag) {
            call.extend([flag, value]);
        }
    }
    let (_, g) = cy.run(&call)?;
    outcome(ctx, &g, Some(false))
}

/// The repositories a grant was asked for: its own and those that were refused whole.
fn asked_repos(g: &Node) -> Vec<String> {
    let refused = g.items("refused").iter().filter_map(|c| {
        let (resource, _) = c.as_str()?.strip_prefix("github:")?.split_once('#')?;
        resource.contains('/').then(|| resource.to_owned())
    });
    let mut repos = sorted_repos(g);
    repos.extend(refused);
    repos.sort();
    repos.dedup();
    repos
}

fn selected_fields(opts: &crate::cli::Opts) -> Result<Vec<&'static str>> {
    if opts.has("--full") {
        return Ok(FIELDS.to_vec());
    }
    let Some(list) = opts.one("--fields") else {
        return Ok(DEFAULT_FIELDS.to_vec());
    };
    let names: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    let unknown: Vec<&str> = names
        .iter()
        .copied()
        .filter(|f| !FIELDS.contains(f))
        .collect();
    if !unknown.is_empty() || names.is_empty() {
        let unknown = if unknown.is_empty() {
            "(none)".to_owned()
        } else {
            unknown.join(",")
        };
        return Err(usage(
            "grants",
            format!("unknown field {unknown}; use any of {}", FIELDS.join(",")),
        ));
    }
    Ok(names
        .iter()
        .filter_map(|n| FIELDS.iter().find(|f| *f == n).copied())
        .collect())
}

pub fn grants(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let flags = [
        Flag::value("--state"),
        Flag::value("--fields"),
        Flag::value("--limit"),
        Flag::switch("--full"),
    ];
    let (opts, _) = parse("grants", args, &flags, (0, Some(0)))?;
    let state = opts.one("--state").unwrap_or("live");
    if !STATES.contains(&state) {
        return Err(usage(
            "grants",
            format!("unknown state {state}; use one of {}", STATES.join(", ")),
        ));
    }
    let fields = selected_fields(&opts)?;
    let limit = opts
        .one("--limit")
        .map_or(Ok(DEFAULT_LIMIT), |l| l.trim().parse::<i64>())
        .ok()
        .filter(|l| *l >= 1)
        .and_then(|l| usize::try_from(l).ok())
        .ok_or_else(|| usage("grants", "--limit needs a positive number"))?;
    let cy = ctx.cy()?;
    let all = grant_list(cy)?;
    let selected: Vec<&Node> = all
        .iter()
        .filter(|g| match state {
            "all" => true,
            "live" => is_live(g),
            _ => g.str("state") == Some(state),
        })
        .collect();
    let shown = &selected[..selected.len().min(limit)];
    let mut rows = Vec::new();
    for g in shown {
        let expires = if fields.contains(&"expires_in") && g.str("state") == Some("active") {
            expires(&grant_show(cy, &id_of(g))?)
        } else {
            None
        };
        let mut row = Node::map();
        for f in &fields {
            let value: Node = match *f {
                "id" => g.get("grant").into(),
                "repos" => g
                    .items("repos")
                    .iter()
                    .map(|r| Node::text(Some(r)))
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into(),
                "expires_in" => expires.clone().into(),
                other => g.get(other).into(),
            };
            row.set(f, value);
        }
        rows.push(row);
    }
    let mut out = Node::object([(
        "count",
        format!("{} of {} total", shown.len(), all.len()).into(),
    )]);
    let noun = if state == "all" {
        String::new()
    } else {
        format!("{state} ")
    };
    let has_rows = !rows.is_empty();
    if has_rows {
        out.set("grants", rows);
    } else {
        out.set("grants", format!("0 {noun}grants"));
    }
    let mut help = Vec::new();
    if has_rows {
        help.push("Run `cy axi grant view <id>` for one grant".to_owned());
    }
    if selected.len() > shown.len() {
        let n = selected.len();
        help.push(format!("Run `cy axi grants --limit {n}` to see all {n}"));
    }
    if state == "live" {
        help.push(
            "Run `cy axi grants --state all` to include ended, denied and expired grants"
                .to_owned(),
        );
    }
    help.push(format!("{REQUEST_HINT} to request one"));
    out.set("help", help);
    Ok(out)
}

fn doctor_summary(d: &Node) -> Vec<String> {
    let mut problems = Vec::new();
    if let Some(e) = d.get("config_error").filter(|e| e.truthy()) {
        problems.push(format!("config: {}", Node::text(Some(e))));
    }
    let empty = Node::map();
    let journal = d.get("journal").unwrap_or(&empty);
    if let Some(b) = journal.get("audit_break").filter(|b| b.truthy()) {
        problems.push(format!("audit chain broken: {}", Node::text(Some(b))));
    }
    for (name, label) in [
        ("failed", "failed effects"),
        ("missing_compensators", "effects without a compensator"),
        ("refused", "refused journal rows"),
    ] {
        if let Some(rows) = journal.get(name).filter(|r| r.truthy()) {
            problems.push(format!("{} {label}", rows.len()));
        }
    }
    for p in d.items("plugins") {
        if p.str("state") == Some("failed") || p.has("error") {
            let why = p
                .get("error")
                .filter(|e| e.truthy())
                .or_else(|| p.get("state"));
            problems.push(format!(
                "plugin {}: {}",
                Node::text(p.get("name")),
                Node::text(why)
            ));
        }
    }
    for p in d.items("projects") {
        if let Some(problem) = p.get("problem").filter(|x| x.truthy()) {
            problems.push(format!(
                "project {}: {}",
                Node::text(p.get("project")),
                Node::text(Some(problem))
            ));
        }
    }
    problems
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn health(d: &Node) -> String {
    let warnings = d.get("warnings").map_or(0, Node::len);
    if d.has("healthy") {
        format!("healthy, {}", plural(warnings, "warning"))
    } else {
        format!(
            "unhealthy, {}, {}",
            plural(doctor_summary(d).len(), "problem"),
            plural(warnings, "warning")
        )
    }
}

/// The enclosing directory with `.cylinder/recipients.toml`, from `PWD` up.
fn find_project(ctx: &Ctx) -> Option<PathBuf> {
    let mut path = ctx.cwd()?;
    loop {
        if path.join(".cylinder/recipients.toml").is_file() {
            return Some(path);
        }
        if !path.pop() {
            return None;
        }
    }
}

fn secrets_counts(listing: &Node) -> String {
    let files = listing.items("files");
    let keys: usize = files.iter().map(|f| f.items("keys").len()).sum();
    format!("{} in {}", plural(keys, "key"), plural(files.len(), "file"))
}

/// The home view inside a grant's workspace: that grant.
fn home_grant(cy: &Cy, id: &str) -> Result<(Node, Vec<String>)> {
    let g = grant_show(cy, id)?;
    let out = Node::object([(
        "grant",
        Node::object([
            ("id", g.get("grant").into()),
            ("state", g.get("state").into()),
            ("subject", g.get("subject").into()),
            (
                "capabilities",
                g.get("capabilities")
                    .cloned()
                    .unwrap_or(Node::List(Vec::new())),
            ),
            ("expires_in", expires(&g).into()),
        ]),
    )]);
    let mut help = vec![
        format!("Run `cy axi grant view {id}` for the whole grant"),
        "Run `cy axi whoami` for this box and role".to_owned(),
    ];
    if g.str("state") != Some("active") {
        help = grant_help(&g, true)
            .into_iter()
            .chain(help.into_iter().skip(1))
            .collect();
    }
    Ok((out, help))
}

/// The home view outside a workspace: counts, the soonest-expiring and the waiting grants, health.
fn home_box(cy: &Cy) -> Result<(Node, Vec<String>)> {
    let grants = grant_list(cy)?;
    let mut active = Vec::new();
    let mut waiting = Vec::new();
    for g in grants.iter().filter(|g| is_live(g)) {
        let full = grant_show(cy, &id_of(g))?;
        if g.str("state") == Some("active") {
            active.push(full);
        } else {
            waiting.push(full);
        }
    }
    let pending = waiting
        .iter()
        .filter(|g| g.str("state") == Some("pending"))
        .count();
    let mut counts = Node::object([("active", active.len().into()), ("pending", pending.into())]);
    if waiting.len() > pending {
        counts.set("approved", waiting.len() - pending);
    }
    let mut out = Node::object([("grants", counts)]);
    let mut soonest: Vec<&Node> = active.iter().collect();
    soonest.sort_by_key(|g| g.str("expires_at").and_then(parse_time).unwrap_or(i64::MAX));
    if !soonest.is_empty() {
        let rows: Vec<Node> = soonest
            .iter()
            .take(3)
            .map(|g| {
                Node::object([
                    ("id", g.get("grant").into()),
                    ("subject", g.get("subject").into()),
                    ("expires_in", expires(g).into()),
                ])
            })
            .collect();
        out.set("expiring", rows);
    }
    if !waiting.is_empty() {
        let rows: Vec<Node> = waiting
            .iter()
            .map(|g| {
                let needs = g
                    .get("needs")
                    .filter(|n| n.truthy())
                    .or_else(|| g.get("state"));
                Node::object([
                    ("id", g.get("grant").into()),
                    ("subject", g.get("subject").into()),
                    ("needs", needs.into()),
                ])
            })
            .collect();
        out.set("waiting", rows);
    }
    let (_, d) = cy.run(&["doctor", "--offline"])?;
    out.set("separation", d.get("separation"));
    out.set("doctor", health(&d));
    let mut help = Vec::new();
    if !waiting.is_empty() {
        help.push("Run `cy axi grant view <id>` to see what a waiting grant needs".to_owned());
    }
    if !active.is_empty() {
        help.push("Run `cy axi grants` to list live grants".to_owned());
    }
    help.push(format!("{REQUEST_HINT} to request a grant"));
    if !d.has("healthy") || d.has("warnings") {
        help.push("Run `cy axi doctor` for problems and warnings".to_owned());
    }
    Ok((out, help))
}

pub fn home(ctx: &Ctx, args: &[String]) -> Result<Node> {
    parse("", args, &[], (0, Some(0)))?;
    let cy = ctx.cy()?;
    let (mut out, mut help) = match ctx.env.get("CYLINDER_GRANT").filter(|g| !g.is_empty()) {
        Some(id) => home_grant(cy, id)?,
        None => home_box(cy)?,
    };
    if let Some(project) = find_project(ctx) {
        match cy.run(&["secret", "list", "--repo-dir", &project.to_string_lossy()]) {
            Ok((_, listing)) => {
                out.set("project", listing.get("project"));
                out.set("secrets", secrets_counts(&listing));
                help.push("Run `cy axi secrets` for the project's secret names".to_owned());
            }
            Err(e) => out.set("secrets", format!("unavailable: {}", e.message)),
        }
    }
    out.set("help", help);
    Ok(out)
}

pub fn whoami(ctx: &Ctx, args: &[String]) -> Result<Node> {
    parse("whoami", args, &[], (0, Some(0)))?;
    let grant = ctx
        .env
        .get("CYLINDER_GRANT")
        .filter(|g| !g.is_empty())
        .cloned();
    let mut out = Node::object([(
        "role",
        if grant.is_some() {
            "job"
        } else {
            "orchestrator"
        }
        .into(),
    )]);
    if let Some(id) = &grant {
        out.set("grant", id.as_str());
    }
    let cy = ctx.cy()?;
    let (_, gh) = cy.run(&["github", "status"])?;
    out.set(
        "box",
        gh.get("box")
            .filter(|b| b.truthy())
            .cloned()
            .unwrap_or_else(|| "not set".into()),
    );
    out.set("mode", gh.get("mode"));
    let app = match gh.get("app") {
        Some(app @ Node::Map(_)) => app.get("slug"),
        other => other,
    };
    let app = app
        .filter(|a| a.truthy())
        .cloned()
        .unwrap_or_else(|| "not set up".into());
    let no_app = app == Node::from("not set up");
    out.set("app", app);
    let mut accounts: Vec<String> = match gh.get("accounts") {
        Some(Node::Map(entries)) => entries.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    };
    accounts.sort();
    out.set("accounts", accounts);
    let (_, d) = cy.run(&["doctor", "--offline"])?;
    out.set("separation", d.get("separation"));
    let mut help = vec![match &grant {
        Some(id) => format!("Run `cy axi grant view {id}` for this job's grant"),
        None => "Run `cy axi` for this box's grants".to_owned(),
    }];
    if no_app {
        help.push(
            "The owner sets the box's GitHub App up with `cy github setup --box <name>`".to_owned(),
        );
    }
    out.set("help", help);
    Ok(out)
}

pub fn doctor(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let (opts, _) = parse("doctor", args, &[Flag::switch("--offline")], (0, Some(0)))?;
    let offline = opts.has("--offline");
    let call: &[&str] = if offline {
        &["doctor", "--offline"]
    } else {
        &["doctor"]
    };
    let (_, d) = ctx.cy()?.run(call)?;
    let plugins = d.items("plugins");
    let mut states: Vec<(String, usize)> = Vec::new();
    for p in plugins {
        let state = Node::text(p.get("state"));
        match states.iter_mut().find(|(s, _)| *s == state) {
            Some(entry) => entry.1 += 1,
            None => states.push((state, 1)),
        }
    }
    states.sort();
    let states = states
        .iter()
        .map(|(s, n)| format!("{n} {s}"))
        .collect::<Vec<_>>()
        .join(", ");
    let empty = Node::map();
    let journal = d.get("journal").unwrap_or(&empty);
    let audit = match journal {
        Node::Map(entries) => entries
            .iter()
            .find(|(k, _)| k == "audit_records")
            .map_or(Node::Int(0), |(_, v)| v.clone()),
        _ => Node::Int(0),
    };
    let mut out = Node::object([
        ("healthy", d.has("healthy").into()),
        ("separation", d.get("separation").into()),
        (
            "plugins",
            format!(
                "{} ({})",
                plugins.len(),
                if states.is_empty() { "none" } else { &states }
            )
            .into(),
        ),
        ("audit_records", audit),
    ]);
    let problems = doctor_summary(&d);
    if problems.is_empty() {
        out.set("problems", "0 problems");
    } else {
        out.set("problems", problems);
    }
    match d.get("warnings").filter(|w| w.truthy()) {
        Some(w) => out.set("warnings", w),
        None => out.set("warnings", "0 warnings"),
    }
    let waiting: Vec<String> = plugins
        .iter()
        .filter(|p| p.has("waiting_for"))
        .map(|p| {
            let names: Vec<String> = p
                .items("waiting_for")
                .iter()
                .map(|w| Node::text(w.get("name")))
                .collect();
            format!(
                "{} waits for {}",
                Node::text(p.get("name")),
                names.join(", ")
            )
        })
        .collect();
    if !waiting.is_empty() {
        out.set("waiting", waiting);
    }
    let mut help = vec!["Run `cy doctor` for the full report".to_owned()];
    if !offline {
        help.push("Run `cy axi doctor --offline` to skip the calls to GitHub".to_owned());
    }
    out.set("help", help);
    Ok(out)
}

pub fn secrets(ctx: &Ctx, args: &[String]) -> Result<Node> {
    let (opts, _) = parse("secrets", args, &[Flag::value("--repo-dir")], (0, Some(0)))?;
    let repo = match opts.one("--repo-dir") {
        None => find_project(ctx).or_else(|| ctx.cwd()).ok_or_else(|| {
            usage(
                "secrets",
                "the current directory is unknown (no PWD); pass --repo-dir <dir>",
            )
        })?,
        Some(dir) if Path::new(dir).is_absolute() => PathBuf::from(dir),
        Some(dir) => ctx
            .cwd()
            .ok_or_else(|| {
                usage(
                    "secrets",
                    "a relative --repo-dir needs PWD; pass an absolute path",
                )
            })?
            .join(dir),
    };
    let (_, listing) = ctx
        .cy()?
        .run(&["secret", "list", "--repo-dir", &repo.to_string_lossy()])?;
    let files = listing.items("files");
    let keys: Vec<Node> = files
        .iter()
        .flat_map(|f| {
            f.items("keys")
                .iter()
                .map(|k| Node::object([("file", f.get("name").into()), ("key", k.clone())]))
        })
        .collect();
    let mut out = Node::object([
        ("project", listing.get("project").into()),
        ("count", secrets_counts(&listing).into()),
    ]);
    if keys.is_empty() {
        out.set("secrets", "0 keys");
    } else {
        out.set("secrets", keys);
    }
    if !files.is_empty() {
        let rows: Vec<Node> = files
            .iter()
            .map(|f| {
                let boxes: Vec<String> = f
                    .items("boxes")
                    .iter()
                    .map(|b| Node::text(Some(b)))
                    .collect();
                Node::object([
                    ("file", f.get("name").into()),
                    ("boxes", boxes.join(" ").into()),
                    ("manifest", f.get("manifest").into()),
                ])
            })
            .collect();
        out.set("files", rows);
    }
    if let Some(problem) = listing.get("manifest_problem").filter(|p| p.truthy()) {
        out.set("manifest_problem", problem);
    }
    out.set(
        "help",
        vec![
            "A job reads a key through a grant with `secret:<owner>/<repo>/<file>/<key>#read`"
                .to_owned(),
            "The owner sets a value with `cy secret set` (values are never shown here)".to_owned(),
        ],
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_summaries_are_truncated_with_a_size_hint() {
        let g = Node::object([
            ("grant", "g_1".into()),
            ("state", "pending".into()),
            ("summary", "x".repeat(500).into()),
        ]);
        let short = grant_view(&g, false);
        let short = short.str("summary").unwrap();
        assert!(short.ends_with(
            "... (truncated, 500 chars total - use --full to see the complete summary)"
        ));
        assert!(short.starts_with(&"x".repeat(300)) && !short.starts_with(&"x".repeat(301)));
        assert_eq!(
            grant_view(&g, true).str("summary"),
            Some("x".repeat(500).as_str())
        );
    }

    #[test]
    fn pending_help_depends_on_who_asks() {
        let g = Node::object([
            ("grant", "g_1".into()),
            ("state", "pending".into()),
            ("needs", "word".into()),
        ]);
        assert!(grant_help(&g, false)[0].starts_with("You decide this one"));
        let job = grant_help(&g, true);
        assert!(job[0].starts_with("Run `cy axi grant g_1 --wait`"));
        assert!(job[1].starts_with("Tell your orchestrator: grant g_1"));
    }
}
