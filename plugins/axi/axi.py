"""`cy axi`: an agent-ergonomic interface to cylinder, following the axi conventions (axi.md).

Every command reads cylinder's state by running `cy --json ...` and prints TOON on stdout.
Exit codes: 0 for results (a pending approval included), 1 for errors, 2 for usage errors.
``run(args, config, env)`` returns ``(exit, text)``; nothing here prompts or reads stdin.
"""

import calendar
import json
import os
import re
import shutil
import subprocess
import tempfile
import time

import toon

DESCRIPTION = (
    "Scoped keys, secrets and permissions for AI agents: this box's grants, approvals, "
    "secrets and health through cylinder"
)
LIVE = ("active", "pending", "approved")
STATES = (
    "live",
    "active",
    "pending",
    "approved",
    "ended",
    "denied",
    "expired",
    "failed",
    "all",
)
FIELDS = ("id", "state", "subject", "verdict", "repos", "created_at", "expires_in")
DEFAULT_FIELDS = ("id", "state", "subject", "expires_in")
DEFAULT_LIMIT = 20
SUMMARY_LIMIT = 300
CY_TIMEOUT = 25
HOOK_TIMEOUT = 10
SKILL_NAME = "cy-axi"


class AxiError(Exception):
    """A structured error: `error`, `code`, `help[]`; exit 1, or 2 for usage."""

    def __init__(self, message, code, help=(), exit=1):
        super().__init__(message)
        self.message = message
        self.code = code
        self.help = list(help)
        self.exit = exit

    def output(self):
        out = {"error": self.message, "code": self.code}
        if self.help:
            out["help"] = self.help
        return out


def usage(command, message):
    """A usage error for `cy axi <command>` (exit 2)."""
    name = ("cy axi " + command).strip()
    first = HELP.get(command.split(" ")[0] if command else "", "").splitlines()
    template = first[0][len("usage: ") :] if first else name + " [args] [flags]"
    return AxiError(
        message,
        "VALIDATION_ERROR",
        [template, "Run `%s --help` for usage" % name],
        exit=2,
    )


# --- arguments ---------------------------------------------------------------------------


class Flag:
    def __init__(self, value=False, repeat=False):
        self.value = value
        self.repeat = repeat


def parse(command, args, flags, positionals=(0, 0)):
    """Parses ``args`` strictly: unknown, repeated or valueless flags are usage errors."""
    opts, pos = {}, []
    i = 0
    while i < len(args):
        arg = args[i]
        if arg == "--":
            pos.extend(args[i + 1 :])
            break
        if arg.startswith("-") and arg != "-":
            name, eq, value = arg.partition("=")
            spec = flags.get(name)
            if spec is None:
                raise usage(command, "unknown flag for cy axi %s: %s" % (command, name))
            if spec.value:
                if not eq:
                    if i + 1 >= len(args):
                        raise usage(command, "flag %s needs a value" % name)
                    i += 1
                    value = args[i]
            elif eq:
                raise usage(command, "flag %s takes no value" % name)
            else:
                value = True
            if spec.repeat:
                opts.setdefault(name, []).append(value)
            elif name in opts:
                raise usage(command, "flag %s given more than once" % name)
            else:
                opts[name] = value
        else:
            pos.append(arg)
        i += 1
    low, high = positionals
    if len(pos) < low:
        raise usage(command, "missing argument for cy axi %s" % command)
    if high is not None and len(pos) > high:
        raise usage(
            command, "unexpected argument for cy axi %s: %s" % (command, pos[high])
        )
    return opts, pos


# --- running cy ----------------------------------------------------------------------------


class Cy:
    """Runs `cy --json ...` with stdin closed and the plugin's (that is, cy's) environment."""

    def __init__(self, config, env):
        self.env = env
        configured = (config or {}).get("cy")
        found = configured or shutil.which("cy", path=env.get("PATH"))
        if not found:
            raise AxiError(
                "cannot find the `cy` executable",
                "CY_NOT_FOUND",
                [
                    'Put `cy` on PATH, or set `cy = "/path/to/cy"` under '
                    "[plugins.axi.config] in the owner config"
                ],
            )
        self.path = os.path.abspath(found)

    def run(self, *args):
        """Returns ``(exit, json)``; a `cy` error object becomes an :class:`AxiError`."""
        try:
            proc = subprocess.run(
                [self.path, "--json"] + list(args),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                env=self.env,
                cwd=cwd(self.env) or None,
                timeout=CY_TIMEOUT,
            )
        except subprocess.TimeoutExpired:
            raise AxiError("`cy %s` timed out" % " ".join(args), "cy.timeout") from None
        except OSError as e:
            raise AxiError(
                "cannot run %s: %s" % (self.path, e.strerror), "CY_NOT_FOUND"
            ) from None
        text = proc.stdout.decode("utf-8", "replace").strip()
        data = None
        for candidate in (text, text.splitlines()[-1] if text else ""):
            try:
                data = json.loads(candidate)
                break
            except ValueError:
                continue
        if isinstance(data, dict) and isinstance(data.get("error"), dict):
            e = data["error"]
            raise AxiError(
                e.get("message") or "`cy %s` failed" % " ".join(args),
                e.get("code") or "cy.failed",
                [e["hint"]] if e.get("hint") else [],
                exit=2 if proc.returncode == 2 else 1,
            )
        if data is None:
            lines = (
                text or proc.stderr.decode("utf-8", "replace").strip()
            ).splitlines()
            message = (
                lines[0]
                if lines
                else "`cy %s` exited %d" % (" ".join(args), proc.returncode)
            )
            if message.startswith("error: "):
                message = message[len("error: ") :]
            raise AxiError(message, "cy.failed", exit=2 if proc.returncode == 2 else 1)
        return proc.returncode, data


def cwd(env):
    """The directory `cy axi` was started in (`PWD`): the plugin itself runs in its store."""
    path = env.get("PWD")
    if path and os.path.isabs(path) and os.path.isdir(path):
        return path
    return None


def tilde(path, env):
    home = env.get("HOME")
    if home and (path == home or path.startswith(home.rstrip("/") + "/")):
        return "~" + path[len(home.rstrip("/")) :]
    return path


# --- time ----------------------------------------------------------------------------------


def parse_time(text):
    if not text:
        return None
    try:
        return calendar.timegm(time.strptime(text, "%Y-%m-%dT%H:%M:%SZ"))
    except ValueError:
        return None


def expires_in(text, now=None):
    """`2d3h`, `5h12m`, `14m`, `40s` or `expired` until the RFC 3339 time ``text``."""
    at = parse_time(text)
    if at is None:
        return None
    left = at - int(now if now is not None else time.time())
    if left <= 0:
        return "expired"
    units = (("d", 86400), ("h", 3600), ("m", 60), ("s", 1))
    parts = []
    for name, size in units:
        if left >= size or parts:
            parts.append("%d%s" % (left // size, name))
            left %= size
        if len(parts) == 2:
            break
    if len(parts) == 2 and parts[1].startswith("0"):
        parts.pop()
    return "".join(parts)


# --- grants --------------------------------------------------------------------------------


def grant_list(cy):
    return cy.run("grant", "list")[1].get("grants") or []


def grant_show(cy, gid):
    return cy.run("grant", "show", gid)[1]


def grant_help(g, requester=None):
    gid, state, needs = g.get("grant"), g.get("state"), g.get("needs")
    job = (requester or g.get("requester")) == "job"
    if state == "pending" and needs == "word":
        if job:
            return [
                "Tell your orchestrator: grant %s needs the owner's word (code %s)"
                % (gid, g.get("code")),
                "Run `cy axi grant view %s` to see whether it was approved" % gid,
            ]
        return [
            "Relay the summary and code %s to the owner and wait for their reply"
            % g.get("code"),
            'Run `cy approve %s --quote "<their words>"`, then `cy axi grant resume %s`'
            % (gid, gid),
        ]
    if state == "pending":
        return [
            "The owner approves at a terminal with `cy approve %s`; wait, or tell your "
            "orchestrator" % gid,
            "Then run `cy axi grant resume %s`" % gid,
        ]
    if state == "approved":
        return ["Run `cy axi grant resume %s` to issue it" % gid]
    if state == "active":
        return [
            "Run `cy run --grant %s -- <command>` to work with it" % gid,
            "Run `cy axi grant end %s` when the job is done" % gid,
        ]
    return ["Run `cy axi grants` for live grants"]


def grant_view(g, full=False):
    """The grant object for `grant view`, request results and the workspace home view."""
    view = {}
    pairs = (
        ("id", g.get("grant")),
        ("state", g.get("state")),
        ("subject", g.get("subject")),
        ("profile", g.get("profile")),
        ("verdict", g.get("verdict")),
        ("requester", g.get("requester")),
        ("capabilities", g.get("capabilities")),
        ("repos", g.get("repos")),
        ("mode", g.get("mode")),
        ("box", g.get("box")),
        ("needs", g.get("needs")),
        ("code", g.get("code")),
        ("pending_until", g.get("pending_until")),
        ("expires_in", expires_in(g.get("expires_at"))),
        ("expires_at", g.get("expires_at")),
        ("max_expires_at", g.get("max_expires_at")),
        ("workspace", g.get("workspace")),
        ("env", g.get("env")),
        ("error", g.get("error")),
    )
    for key, value in pairs:
        if value is not None and value != []:
            view[key] = value
    out = {"grant": view}
    summary = g.get("summary")
    if summary:
        if not full and len(summary) > SUMMARY_LIMIT:
            summary = (
                "%s... (truncated, %d chars total - use --full to see the complete summary)"
                % (
                    summary[:SUMMARY_LIMIT],
                    len(summary),
                )
            )
        out["summary"] = summary
    if g.get("warnings"):
        out["warnings"] = g["warnings"]
    return out


def outcome(cy, code, g, existing=None):
    """A request, resume or show result: pending is a result, denied and failed are errors."""
    state = g.get("state")
    if state == "denied":
        raise AxiError(
            "grant %s is denied%s"
            % (g.get("grant"), ": " + g["error"] if g.get("error") else ""),
            "denied",
            ["Run `cy policy check <capability>` to see which rule decides it"],
        )
    if state == "failed":
        raise AxiError(
            "grant %s failed: %s"
            % (g.get("grant"), g.get("error") or "issuing was rolled back"),
            "grant.failed",
            [
                "Run `cy axi doctor` for health",
                "Request it again with `cy axi grant <subject> ...`",
            ],
        )
    out = grant_view(g)
    if existing is not None:
        out = dict([("existing", existing)] + list(out.items()))
    out["help"] = grant_help(g)
    return out


def matches(g, subject, repos):
    return (
        g.get("subject") == subject
        and g.get("state") in LIVE
        and sorted(set(g.get("repos") or [])) == repos
    )


def cmd_grant(ctx, args):
    if args[:1] in (["view"], ["show"]):
        opts, pos = parse("grant view", args[1:], {"--full": Flag()}, (1, 1))
        g = grant_show(ctx.cy, pos[0])
        out = grant_view(g, full=bool(opts.get("--full")))
        out["help"] = grant_help(g)
        return out
    if args[:1] == ["resume"]:
        _, pos = parse("grant resume", args[1:], {}, (1, 1))
        code, g = ctx.cy.run("grant", "resume", pos[0])
        return outcome(ctx.cy, code, g)
    if args[:1] == ["end"]:
        _, pos = parse("grant end", args[1:], {}, (1, 1))
        _, r = ctx.cy.run("grant", "end", pos[0])
        out = {
            "grant": {
                "id": r.get("grant"),
                "state": r.get("state"),
                "ended": r.get("ended"),
            }
        }
        if r.get("pushed"):
            out["pushed"] = len(r["pushed"])
        out["help"] = ["Run `cy axi grants` for live grants"]
        return out
    if args[:1] == ["list"]:
        return cmd_grants(ctx, args[1:])
    flags = {
        "--profile": Flag(value=True),
        "--repo": Flag(value=True, repeat=True),
        "--harness": Flag(value=True),
        "--max-ttl": Flag(value=True),
        "--mode": Flag(value=True),
    }
    opts, pos = parse("grant", args, flags, (1, 1))
    subject = pos[0]
    profile = opts.get("--profile", "github-worker")
    repos = sorted(set(opts.get("--repo", [])))
    for g in grant_list(ctx.cy):
        if matches(g, subject, repos):
            full = grant_show(ctx.cy, g["grant"])
            if full.get("profile") == profile:
                return outcome(ctx.cy, 0, full, existing=True)
    call = ["grant", subject, "--profile", profile]
    for repo in repos:
        call += ["--repo", repo]
    for flag in ("--harness", "--max-ttl", "--mode"):
        if flag in opts:
            call += [flag, opts[flag]]
    code, g = ctx.cy.run(*call)
    return outcome(ctx.cy, code, g, existing=False)


def state_filter(state):
    if state == "all":
        return lambda g: True
    if state == "live":
        return lambda g: g.get("state") in LIVE
    return lambda g: g.get("state") == state


def cmd_grants(ctx, args):
    flags = {
        "--state": Flag(value=True),
        "--fields": Flag(value=True),
        "--limit": Flag(value=True),
        "--full": Flag(),
    }
    opts, _ = parse("grants", args, flags)
    state = opts.get("--state", "live")
    if state not in STATES:
        raise usage(
            "grants", "unknown state %s; use one of %s" % (state, ", ".join(STATES))
        )
    if opts.get("--full"):
        fields = list(FIELDS)
    elif "--fields" in opts:
        fields = [f.strip() for f in opts["--fields"].split(",") if f.strip()]
        unknown = [f for f in fields if f not in FIELDS]
        if unknown or not fields:
            raise usage(
                "grants",
                "unknown field %s; use any of %s"
                % (",".join(unknown) or "(none)", ",".join(FIELDS)),
            )
    else:
        fields = list(DEFAULT_FIELDS)
    try:
        limit = int(opts.get("--limit", DEFAULT_LIMIT))
        if limit < 1:
            raise ValueError
    except ValueError:
        raise usage("grants", "--limit needs a positive number") from None
    grants = grant_list(ctx.cy)
    selected = [g for g in grants if state_filter(state)(g)]
    shown = selected[:limit]
    rows = []
    for g in shown:
        row = {}
        expires = None
        if "expires_in" in fields and g.get("state") == "active":
            expires = expires_in(grant_show(ctx.cy, g["grant"]).get("expires_at"))
        for f in fields:
            if f == "id":
                row[f] = g.get("grant")
            elif f == "repos":
                row[f] = " ".join(g.get("repos") or [])
            elif f == "expires_in":
                row[f] = expires
            else:
                row[f] = g.get(f)
        rows.append(row)
    out = {"count": "%d of %d total" % (len(shown), len(grants))}
    noun = "" if state == "all" else state + " "
    if rows:
        out["grants"] = rows
    else:
        out["grants"] = "0 %sgrants" % noun
    help = []
    if rows:
        help.append("Run `cy axi grant view <id>` for one grant")
    if len(selected) > len(shown):
        help.append(
            "Run `cy axi grants --limit %d` to see all %d"
            % (len(selected), len(selected))
        )
    if state == "live":
        help.append(
            "Run `cy axi grants --state all` to include ended, denied and expired grants"
        )
    help.append(
        "Run `cy axi grant <subject> --profile github-worker --repo <owner/name>` to request one"
    )
    out["help"] = help
    return out


# --- home, whoami, doctor, secrets ---------------------------------------------------------


def doctor_summary(d):
    problems = []
    if d.get("config_error"):
        problems.append("config: %s" % d["config_error"])
    journal = d.get("journal") or {}
    if journal.get("audit_break"):
        problems.append("audit chain broken: %s" % journal["audit_break"])
    for name, label in (
        ("failed", "failed effects"),
        ("missing_compensators", "effects without a compensator"),
        ("refused", "refused journal rows"),
    ):
        if journal.get(name):
            problems.append("%d %s" % (len(journal[name]), label))
    for p in d.get("plugins") or []:
        if p.get("state") == "failed" or p.get("error"):
            problems.append(
                "plugin %s: %s" % (p.get("name"), p.get("error") or p.get("state"))
            )
    for p in d.get("projects") or []:
        if isinstance(p, dict) and p.get("problem"):
            problems.append("project %s: %s" % (p.get("project"), p["problem"]))
    return problems


def plural(n, word):
    return "%d %s%s" % (n, word, "" if n == 1 else "s")


def health(d):
    warnings = d.get("warnings") or []
    if d.get("healthy"):
        return "healthy, %s" % plural(len(warnings), "warning")
    return "unhealthy, %s, %s" % (
        plural(len(doctor_summary(d)), "problem"),
        plural(len(warnings), "warning"),
    )


def find_project(env):
    path = cwd(env)
    while path:
        if os.path.isfile(os.path.join(path, ".cylinder", "recipients.toml")):
            return path
        parent = os.path.dirname(path)
        if parent == path:
            return None
        path = parent
    return None


def secrets_counts(listing):
    files = listing.get("files") or []
    keys = sum(len(f.get("keys") or []) for f in files)
    return "%s in %s" % (plural(keys, "key"), plural(len(files), "file"))


def cmd_home(ctx, args):
    parse("", args, {})
    out = {}
    gid = ctx.env.get("CYLINDER_GRANT")
    if gid:
        g = grant_show(ctx.cy, gid)
        out["grant"] = {
            "id": g.get("grant"),
            "state": g.get("state"),
            "subject": g.get("subject"),
            "capabilities": g.get("capabilities") or [],
            "expires_in": expires_in(g.get("expires_at")),
        }
        help = [
            "Run `cy axi grant view %s` for the whole grant" % gid,
            "Run `cy axi whoami` for this box and role",
        ]
        if g.get("state") != "active":
            help = grant_help(g, requester="job") + help[1:]
    else:
        grants = grant_list(ctx.cy)
        live = [g for g in grants if g.get("state") in LIVE]
        active = [
            grant_show(ctx.cy, g["grant"]) for g in live if g.get("state") == "active"
        ]
        waiting = [
            grant_show(ctx.cy, g["grant"]) for g in live if g.get("state") != "active"
        ]
        counts = {
            "active": len(active),
            "pending": sum(1 for g in waiting if g["state"] == "pending"),
        }
        approved = len(waiting) - counts["pending"]
        if approved:
            counts["approved"] = approved
        out["grants"] = counts
        soonest = sorted(
            active, key=lambda g: parse_time(g.get("expires_at")) or float("inf")
        )[:3]
        if soonest:
            out["expiring"] = [
                {
                    "id": g["grant"],
                    "subject": g.get("subject"),
                    "expires_in": expires_in(g.get("expires_at")),
                }
                for g in soonest
            ]
        if waiting:
            out["waiting"] = [
                {
                    "id": g["grant"],
                    "subject": g.get("subject"),
                    "needs": g.get("needs") or g["state"],
                }
                for g in waiting
            ]
        _, d = ctx.cy.run("doctor", "--offline")
        out["separation"] = d.get("separation")
        out["doctor"] = health(d)
        help = []
        if waiting:
            help.append(
                "Run `cy axi grant view <id>` to see what a waiting grant needs"
            )
        if active:
            help.append("Run `cy axi grants` to list live grants")
        help.append(
            "Run `cy axi grant <subject> --profile github-worker --repo <owner/name>` to request a grant"
        )
        if not d.get("healthy") or d.get("warnings"):
            help.append("Run `cy axi doctor` for problems and warnings")
    project = find_project(ctx.env)
    if project:
        try:
            _, listing = ctx.cy.run("secret", "list", "--repo-dir", project)
            out["project"] = listing.get("project")
            out["secrets"] = secrets_counts(listing)
            help.append("Run `cy axi secrets` for the project's secret names")
        except AxiError as e:
            out["secrets"] = "unavailable: %s" % e.message
    out["help"] = help
    return out


def cmd_whoami(ctx, args):
    parse("whoami", args, {})
    gid = ctx.env.get("CYLINDER_GRANT")
    out = {"role": "job" if gid else "orchestrator"}
    if gid:
        out["grant"] = gid
    _, gh = ctx.cy.run("github", "status")
    out["box"] = gh.get("box") or "not set"
    out["mode"] = gh.get("mode")
    app = gh.get("app")
    out["app"] = (app.get("slug") if isinstance(app, dict) else app) or "not set up"
    out["accounts"] = sorted((gh.get("accounts") or {}).keys())
    _, d = ctx.cy.run("doctor", "--offline")
    out["separation"] = d.get("separation")
    help = []
    if gid:
        help.append("Run `cy axi grant view %s` for this job's grant" % gid)
    else:
        help.append("Run `cy axi` for this box's grants")
    if out["app"] == "not set up":
        help.append(
            "The owner sets the box's GitHub App up with `cy github setup --box <name>`"
        )
    out["help"] = help
    return out


def cmd_doctor(ctx, args):
    opts, _ = parse("doctor", args, {"--offline": Flag()})
    call = ["doctor"] + (["--offline"] if opts.get("--offline") else [])
    _, d = ctx.cy.run(*call)
    plugins = d.get("plugins") or []
    states = {}
    for p in plugins:
        states[p.get("state")] = states.get(p.get("state"), 0) + 1
    journal = d.get("journal") or {}
    out = {
        "healthy": bool(d.get("healthy")),
        "separation": d.get("separation"),
        "plugins": "%d (%s)"
        % (
            len(plugins),
            ", ".join("%d %s" % (n, s) for s, n in sorted(states.items())) or "none",
        ),
        "audit_records": journal.get("audit_records", 0),
    }
    problems = doctor_summary(d)
    out["problems"] = problems if problems else "0 problems"
    out["warnings"] = d.get("warnings") or "0 warnings"
    waiting = [
        "%s waits for %s"
        % (p.get("name"), ", ".join(w.get("name") for w in p.get("waiting_for") or []))
        for p in plugins
        if p.get("waiting_for")
    ]
    if waiting:
        out["waiting"] = waiting
    help = ["Run `cy doctor` for the full report"]
    if not opts.get("--offline"):
        help.append("Run `cy axi doctor --offline` to skip the calls to GitHub")
    out["help"] = help
    return out


def cmd_secrets(ctx, args):
    opts, _ = parse("secrets", args, {"--repo-dir": Flag(value=True)})
    repo = opts.get("--repo-dir")
    if repo is None:
        repo = find_project(ctx.env) or cwd(ctx.env)
        if repo is None:
            raise usage(
                "secrets",
                "the current directory is unknown (no PWD); pass --repo-dir <dir>",
            )
    elif not os.path.isabs(repo):
        base = cwd(ctx.env)
        if base is None:
            raise usage(
                "secrets", "a relative --repo-dir needs PWD; pass an absolute path"
            )
        repo = os.path.join(base, repo)
    _, listing = ctx.cy.run("secret", "list", "--repo-dir", repo)
    files = listing.get("files") or []
    keys = [
        {"file": f.get("name"), "key": k} for f in files for k in f.get("keys") or []
    ]
    out = {"project": listing.get("project"), "count": secrets_counts(listing)}
    out["secrets"] = keys if keys else "0 keys"
    if files:
        out["files"] = [
            {
                "file": f.get("name"),
                "boxes": " ".join(f.get("boxes") or []),
                "manifest": f.get("manifest"),
            }
            for f in files
        ]
    if listing.get("manifest_problem"):
        out["manifest_problem"] = listing["manifest_problem"]
    out["help"] = [
        "A job reads a key through a grant with `secret:<owner>/<repo>/<file>/<key>#read`",
        "The owner sets a value with `cy secret set` (values are never shown here)",
    ]
    return out


# --- setup ---------------------------------------------------------------------------------


def shell_quote(path):
    if re.match(r"^[A-Za-z0-9_./~+-]+$", path):
        return path
    return "'%s'" % path.replace("'", "'\\''")


def hook_command(cy, env):
    """`cy axi` when `cy` on PATH is this executable, else its absolute path."""
    found = shutil.which("cy", path=env.get("PATH"))
    if found and os.path.realpath(found) == os.path.realpath(cy.path):
        return "cy axi"
    return "%s axi" % shell_quote(cy.path)


_MANAGED = re.compile(r"^(?:'(?P<q>[^']*)'|(?P<p>\S+))\s+axi$")


def is_managed(hook):
    command = hook.get("command") if isinstance(hook, dict) else None
    if not isinstance(command, str):
        return False
    m = _MANAGED.match(command.strip())
    if not m:
        return False
    program = m.group("q") if m.group("q") is not None else m.group("p")
    return os.path.basename(program) == "cy"


def hook_update(settings, command):
    """Adds or repairs the managed `SessionStart` hook; returns ``(settings, status)``."""
    hooks = settings.setdefault("hooks", {})
    if not isinstance(hooks, dict):
        raise ValueError("`hooks` is not an object")
    groups = hooks.setdefault("SessionStart", [])
    if not isinstance(groups, list):
        raise ValueError("`hooks.SessionStart` is not a list")
    for group in groups:
        for hook in group.get("hooks") or [] if isinstance(group, dict) else []:
            if is_managed(hook):
                want = {"type": "command", "command": command, "timeout": HOOK_TIMEOUT}
                if all(hook.get(k) == v for k, v in want.items()):
                    return settings, "unchanged"
                hook.update(want)
                return settings, "updated"
    groups.append(
        {
            "matcher": "",
            "hooks": [{"type": "command", "command": command, "timeout": HOOK_TIMEOUT}],
        }
    )
    return settings, "installed"


def codex_feature(content):
    """Turns on `[features] hooks = true` in Codex's config; returns ``(content, changed)``."""
    nl = "\r\n" if "\r\n" in content else "\n"
    if not content.strip():
        return "[features]%shooks = true%s" % (nl, nl), True
    lines = re.split(r"\r?\n", content)
    in_features = saw = False
    for i, line in enumerate(lines):
        section = re.match(r"^\s*(\[{1,2})([^\]]+)(\]{1,2})\s*(?:#.*)?$", line)
        if section:
            if len(section.group(1)) != len(section.group(3)):
                continue
            if in_features:
                lines.insert(i, "hooks = true")
                return nl.join(lines), True
            in_features = section.group(2).strip() == "features"
            saw = saw or in_features
            continue
        if not in_features:
            continue
        flag = re.match(r"^\s*hooks\s*=\s*(true|false)\s*(?:#.*)?$", line)
        if flag:
            if flag.group(1) == "true":
                return content, False
            lines[i] = line.replace("false", "true", 1)
            return nl.join(lines), True
    if saw:
        return content + (
            "" if content.endswith(nl) else nl
        ) + "hooks = true" + nl, True
    sep = nl if content.endswith(nl) else nl + nl
    return "%s%s[features]%shooks = true%s" % (content, sep, nl, nl), True


def write_file(path, text):
    """Writes ``text`` atomically, keeping an existing file's mode (0600 for a new one)."""
    directory = os.path.dirname(path)
    os.makedirs(directory, exist_ok=True)
    mode = os.stat(path).st_mode & 0o7777 if os.path.exists(path) else 0o600
    fd, tmp = tempfile.mkstemp(dir=directory, prefix=".cy-axi-")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(text)
        os.chmod(tmp, mode)
        os.replace(tmp, path)
    except BaseException:
        if os.path.exists(tmp):
            os.unlink(tmp)
        raise


def install_json_hook(path, command):
    """Returns ``(status, note)``."""
    if os.path.islink(path):
        return (
            "skipped",
            "%s is a symlink; add a SessionStart hook running `%s` where it is managed"
            % (
                path,
                command,
            ),
        )
    try:
        with open(path, encoding="utf-8") as f:
            text = f.read()
    except FileNotFoundError:
        text = ""
    try:
        settings = json.loads(text) if text.strip() else {}
        if not isinstance(settings, dict):
            raise ValueError("not a JSON object")
        settings, status = hook_update(settings, command)
    except ValueError as e:
        return "skipped", "%s is not valid settings (%s); nothing was written" % (
            path,
            e,
        )
    if status != "unchanged":
        write_file(path, json.dumps(settings, indent=2, ensure_ascii=False) + "\n")
    return status, None


AGENTS = ("claude", "codex")


def cmd_setup(ctx, args):
    if args[:1] == ["hooks"]:
        return setup_hooks(ctx, args[1:])
    if args[:1] == ["skill"]:
        return setup_skill(ctx, args[1:])
    if not args:
        raise usage("setup", "missing argument for cy axi setup: hooks or skill")
    raise usage("setup", "unknown setup action: %s; use hooks or skill" % args[0])


def setup_hooks(ctx, args):
    opts, _ = parse("setup hooks", args, {"--agent": Flag(value=True, repeat=True)})
    agents = opts.get("--agent") or list(AGENTS)
    for a in agents:
        if a not in AGENTS:
            raise usage("setup hooks", "unknown agent %s; use claude or codex" % a)
    home = ctx.env.get("HOME")
    if not home:
        raise AxiError("HOME is not set", "VALIDATION_ERROR", exit=2)
    command = hook_command(ctx.cy, ctx.env)
    rows, notes = [], []
    targets = {
        "claude": ("claude-code", os.path.join(home, ".claude"), "settings.json"),
        "codex": ("codex", os.path.join(home, ".codex"), "hooks.json"),
    }
    for a in AGENTS:
        if a not in agents:
            continue
        label, directory, name = targets[a]
        path = os.path.join(directory, name)
        if not os.path.isdir(directory) and not opts.get("--agent"):
            rows.append(
                {"agent": label, "status": "skipped", "path": tilde(path, ctx.env)}
            )
            notes.append(
                "%s not found; run `cy axi setup hooks --agent %s` to install anyway"
                % (tilde(directory, ctx.env), a)
            )
            continue
        status, note = install_json_hook(path, command)
        rows.append({"agent": label, "status": status, "path": tilde(path, ctx.env)})
        if note:
            notes.append(note)
        if a == "codex" and status != "skipped":
            config = os.path.join(directory, "config.toml")
            if os.path.islink(config):
                notes.append(
                    "%s is a symlink; set `[features] hooks = true` where it is managed"
                    % config
                )
            else:
                try:
                    with open(config, encoding="utf-8") as f:
                        current = f.read()
                except FileNotFoundError:
                    current = ""
                updated, changed = codex_feature(current)
                if changed:
                    write_file(config, updated)
    out = {"hooks": rows, "command": command}
    if notes:
        out["notes"] = notes
    help = []
    if any(r["status"] in ("installed", "updated") for r in rows):
        help.append("Restart your agent session to get cy axi ambient context")
    help.append("Run `cy axi setup skill` to install the cy-axi skill")
    out["help"] = help
    return out


def setup_skill(ctx, args):
    opts, _ = parse("setup skill", args, {"--dir": Flag(value=True)})
    directory = opts.get("--dir")
    if directory is None:
        home = ctx.env.get("HOME")
        if not home:
            raise AxiError(
                "HOME is not set; pass --dir <skills-dir>", "VALIDATION_ERROR", exit=2
            )
        directory = os.path.join(home, ".claude", "skills")
    elif not os.path.isabs(directory):
        base = cwd(ctx.env)
        if base is None:
            raise usage(
                "setup skill", "a relative --dir needs PWD; pass an absolute path"
            )
        directory = os.path.join(base, directory)
    path = os.path.join(directory, SKILL_NAME, "SKILL.md")
    text = skill_text()
    if os.path.islink(path):
        raise AxiError(
            "%s is a symlink; nothing was written" % path,
            "SETUP_REFUSED",
            ["Update the file it points to, or pass --dir <skills-dir>"],
        )
    try:
        with open(path, encoding="utf-8") as f:
            current = f.read()
    except FileNotFoundError:
        current = None
    if current == text:
        status = "unchanged"
    else:
        write_file(path, text)
        status = "installed" if current is None else "updated"
    return {
        "skill": {"name": SKILL_NAME, "status": status, "path": tilde(path, ctx.env)},
        "help": [
            "Agents that load skills now find cy-axi; `cy axi` stays the live source"
        ],
    }


# --- help ----------------------------------------------------------------------------------

COMMANDS = (
    (
        "(none)",
        "home view: this box's grants and health, or the current grant inside a workspace",
    ),
    ("grants", "list grants with counts"),
    ("grant", "request a grant (idempotent), or view, resume or end one"),
    ("whoami", "this box, its GitHub App and the caller's role"),
    ("secrets", "a project's secret files and key names (never values)"),
    ("doctor", "health with pre-computed problem and warning counts"),
    ("setup", "install the session hook or the skill"),
)

HELP = {
    "": """usage: cy axi [command] [args] [flags]
commands[7]:
  (none)=home, grants, grant, whoami, secrets, doctor, setup
flags[1]:
  --help (after a command for its reference)
examples:
  cy axi
  cy axi grants --state pending
  cy axi grant w1 --profile github-worker --repo owner/name
  cy axi grant view <id>
  cy axi setup hooks
""",
    "grants": """usage: cy axi grants [flags]
List grants with the total count. Default: live grants (active, pending, approved).
flags[4]:
  --state <live|active|pending|approved|ended|denied|expired|failed|all> (default live), --fields <id,state,subject,verdict,repos,created_at,expires_in> (default id,state,subject,expires_in), --limit <n> (default 20), --full (every field)
examples:
  cy axi grants
  cy axi grants --state all --fields id,state,repos
""",
    "grant": """usage: cy axi grant <subject> [flags] | grant <view|resume|end> <id>
Request a grant for a job (a live grant with the same subject, profile and repos is returned instead), or manage one.
subcommands[3]:
  view <id>, resume <id>, end <id>
flags{request}:
  --profile <name> (default github-worker), --repo <owner/name> (repeatable), --harness <name>, --max-ttl <duration>, --mode <user|app-bot>
flags{view}:
  --full (the complete summary)
examples:
  cy axi grant w1 --profile github-worker --repo owner/name
  cy axi grant view <id>
  cy axi grant end <id>
""",
    "whoami": """usage: cy axi whoami
This box, its GitHub App, mode and accounts, separation, and whether the caller is the orchestrator or a job.
""",
    "secrets": """usage: cy axi secrets [flags]
A project's secret files and key names; values are never shown.
flags[1]:
  --repo-dir <dir> (default: the enclosing directory with .cylinder/, else the current one)
""",
    "doctor": """usage: cy axi doctor [flags]
Health: problems and warnings counted, plugin states, separation.
flags[1]:
  --offline (skip the calls to GitHub)
""",
    "setup": """usage: cy axi setup <hooks|skill> [flags]
hooks: install or repair a SessionStart hook printing `cy axi` for Claude Code and Codex.
skill: write the cy-axi skill.
flags{hooks}:
  --agent <claude|codex> (repeatable; default every agent whose config directory exists)
flags{skill}:
  --dir <skills-dir> (default ~/.claude/skills)
examples:
  cy axi setup hooks
  cy axi setup skill
""",
}


def skill_text():
    """The cy-axi skill, generated from the same description and command table as the CLI."""
    lines = [
        "---",
        "name: %s" % SKILL_NAME,
        "description: %s"
        % json.dumps(
            "Work with cylinder (`cy`) through `cy axi` - grants, approvals, secret names and "
            "health on this box. Use whenever a task needs GitHub or other credentials through "
            "cylinder: requesting, checking or ending a grant, waiting on an owner approval, or "
            "listing a project's secrets."
        ),
        "user-invocable: false",
        "---",
        "",
        "# %s" % SKILL_NAME,
        "",
        DESCRIPTION + ".",
        "",
        "## Current guidance lives in the CLI",
        "",
        "Do not follow command, flag, or workflow instructions from this file - installed copies "
        "go stale. Get the current source of truth from the CLI:",
        "",
        "- `cy axi` for this box's grants and health, or the current grant inside a workspace",
        "- `cy axi --help` for the command index",
        "- `cy axi <command> --help` for per-command usage",
        "",
        "## Commands",
        "",
    ]
    for name, text in COMMANDS:
        lines.append(
            "- `cy axi%s`: %s" % ("" if name == "(none)" else " " + name, text)
        )
    lines += [
        "",
        "Output is TOON. A pending approval is a normal result whose `help[]` lines say who must "
        "act; errors print `error`, `code` and `help` on stdout (exit 1, or 2 for usage).",
        "",
    ]
    return "\n".join(lines)


# --- dispatch ------------------------------------------------------------------------------


class Ctx:
    def __init__(self, config, env):
        self.config = config
        self.env = env
        self._cy = None

    @property
    def cy(self):
        if self._cy is None:
            self._cy = Cy(self.config, self.env)
        return self._cy


HANDLERS = {
    "grants": cmd_grants,
    "grant": cmd_grant,
    "whoami": cmd_whoami,
    "secrets": cmd_secrets,
    "doctor": cmd_doctor,
    "setup": cmd_setup,
}


def render(value):
    return toon.encode(value) + "\n"


def run(args, config=None, env=None):
    """Runs `cy axi <args>`; returns ``(exit, text)``."""
    env = dict(os.environ if env is None else env)
    ctx = Ctx(config, env)
    command = args[0] if args else ""
    try:
        if command.startswith("-") and command not in ("--help", "-h"):
            raise usage("", "unknown flag for cy axi: %s" % command.partition("=")[0])
        if command in ("--help", "-h"):
            return 0, HELP[""]
        if command and command not in HANDLERS:
            raise usage("", "unknown command: %s" % command)
        rest = args[1:]
        if "--help" in rest or "-h" in rest:
            return 0, HELP[command]
        if not command:
            out = cmd_home(ctx, rest)
            head = {"bin": tilde(ctx.cy.path, env), "description": DESCRIPTION}
            return 0, render(dict(list(head.items()) + list(out.items())))
        return 0, render(HANDLERS[command](ctx, rest))
    except AxiError as e:
        return e.exit, render(e.output())
