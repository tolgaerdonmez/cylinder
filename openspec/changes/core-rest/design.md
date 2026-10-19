# Design

## Context

See proposal.md - Why.
V1 left a kernel that computes a floor from three `RuleSet`s, where the project set carries a bare `accepted` flag, and a generic runtime with `isolate` (a child scope sharing the caller's fiber), diagnostics without scope or provider information, and `#[derive(Inject)]`.
Nothing reads project files, stores acceptance or loads owner configuration yet; `cy` has only `gc` and `doctor`.
Constraints: no daemon (every decision is a short-lived process), agents can write the project repository and, on macOS, everything the owner's user can write (K-4: tiers are advisory there), and V2 (`github-slice`) is being built in parallel on the same V1 base, so new code goes into new modules where possible.

## Goals / Non-Goals

**Goals:**

- One function that turns (built-in, owner, project candidate, project accepted) into a verdict, so every command and later phase decides the same way.
- Project inputs that no worktree state can influence.
- Runtime scopes that later phases use for grants (`isolate("workspace")`) without new core work.

**Non-Goals:**

- The P-2 default tables and requester roles (V2); this phase adds only the locked `env=prod` built-in rule because labels arrive here.
- The owner factor itself (V2, P-9): acceptance takes a factor record, and the CLI reports pending until a factor exists on the box.
- A GitHub-API project source (needs the App token from V2); the source is a replaceable service instead.
- Event isolation per scope: listeners stay runtime-wide, as in V1.

## Approach

```
cy policy check|status|accept, cy doctor
   │
   ├─ policy::Owner::load()        owner cylinder.toml ([kernel], [plugins], [projects], [[label]])
   │                               + owner policy.toml  → Kernel (built-in + owner layers)
   ├─ project::resolve()           project-source service → ProjectInputs {commit, policy.toml, cylinder.toml, stale}
   │     └─ GitSource              ls-remote --symref <canonical url> HEAD; fetch into <state>/projects/<o>/<r>.git
   ├─ project::acceptance          policy_acceptance table (+ audit in the same transaction)
   ├─ kernel::ProjectLayer         candidate (parsed or located error) + accepted (parsed) → Kernel::with_project
   ├─ scope::open_project()        ctx.scope("project o/r", ["policy","project"]) provides `project`
   └─ Kernel::decide(scope ctx)    parse → allowlist → floor(layers, labels, acceptance) → policy/decide → max
```

- **Verdict computation (kernel).** For one canonical capability the kernel computes `eval(files, trusted)`: labels = owner labels plus, when the capability is inside the project's resources, the files' labels; base = owner's best rule, else built-in's, else the fallback; if `trusted`, the project's best rule replaces base unless base is locked and the project rule is looser; if not `trusted`, the result is the strictest of base-without-project-labels, base-with-project-labels and the project rule. The project layer then resolves to: malformed candidate → deny; candidate hash equals accepted hash → `eval(candidate, trusted)`; accepted exists → `max(eval(candidate, untrusted), eval(accepted, trusted))`; otherwise `eval(candidate, untrusted)`. The policy waterfall and the final `max` stay as in V1.
- **Inputs (cylinder).** `ProjectInputs` holds the commit, both files' text and a stale flag; its content hash covers both files and their presence. The kernel never sees git: it receives parsed `ProjectRules` (rules, labels, resources, hash).
- **Acceptance (cylinder).** A host table in the state database stores the accepted text, so the accepted verdict can be recomputed after the default branch moves; accepting writes the row and a `policy.accept` audit record in one transaction.
- **Scopes (core).** `Ctx::scope(label, isolated)` creates a child scope plus an active, spec-less fiber that owns it; the fiber is a disposer effect of the caller, so scopes nest and tear down like plugins. `Ctx::intercept(plugin, table)` creates a child scope carrying a config override that `Catalog::load` merges in as the highest-precedence layer.
- **Diagnostics (core + cylinder).** The runtime reports scope paths, providers per scope and candidates per missing service, all `Serialize`. `cy doctor` boots the catalog (`policy-layers` is the only first-party plugin so far) from the built-in config layer plus the owner's `cylinder.toml`, and reports project status from the private store without fetching.

## Design Decisions

- **Stricter-of over a diff of rules.** Alternative: compare candidate and accepted rule by rule and gate only "looser" changes. Deciding whether a change loosens anything needs every capability; computing both verdicts per decision is exact, cheap and covers deleted rules, deleted labels and narrowed resources uniformly (AR-4).
- **Untrusted content can only add strictness, labels included.** Alternative: apply unaccepted labels as written. A label can select a looser rule (an owner `env=dev` = `auto` rule), so unaccepted labels are evaluated both with and without and the stricter wins.
- **Private ref store over the GitHub API in this phase.** Alternative: the GitHub API with an App token (P-5's other option). The API needs V2's App; the private bare repository needs only `git`, works for any host and is what the API source will replace through the same `project-source` service.
- **Canonical URL from the project name, overridable only by owner config.** Alternative: the worktree's `origin` URL. A worker can change its remote; the slug-derived URL and the owner's `[projects]` table cannot be changed from the repository.
- **Malformed candidate denies.** Alternative: fall back to the accepted content. Falling back would let a worker drop unaccepted stricter rules by breaking the file; denying is the fail-closed reading of N-7 and the error names file and line.
- **Offline falls back to the last fetched commit.** Alternative: deny when the remote is unreachable. The cached commit is still cylinder-resolved and still bounded by the accepted content, so it is safe, and short network loss does not stop all work; the result is marked stale.
- **Acceptance stores text, not only a hash.** Alternative: store the hash and re-read the accepted commit from git. The text is small, survives force-pushes and garbage collection of the accepted commit, and keeps the decision independent of git availability.
- **Scopes own a fiber.** Alternative: keep V1's `isolate` only (scopes share the caller's fiber). A grant or project scope must be disposable on its own; giving it a fiber reuses the existing reverse-order teardown instead of adding a second mechanism.

## Risks / Trade-offs

- [macOS: the same user can edit the acceptance table, the private ref store or `~/.gitconfig` `insteadOf` rules] → K-4 already states tiers are advisory on macOS; on Linux (V6) the state directory and its git store belong to the `cylinder` user.
- [Fetching on every `cy policy check` costs a network round trip] → acceptable for policy commands; hot paths (`git-credential`) never decide policy; V2's grant path may reuse one resolution per command.
- [A fetch of a private repository needs the owner's git credentials] → the fetch uses the owner's normal git configuration (env stripped, no prompt); the GitHub-API source replaces it once V2's App exists.
- [Breaking V1 types (`RuleSet.accepted`, `Layers.project`) collides with V2 edits to the kernel] → the change is confined to `kernel/{mod,rules}.rs` signatures; new logic lives in new files.
- [Owner-config `[[label]]` entries are global] → labels only add classification; they can select stricter or looser owner rules exactly as the owner wrote them.
