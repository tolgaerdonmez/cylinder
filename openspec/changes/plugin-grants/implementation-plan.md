# Implementation Plan

Built on the branch `core-faults-2` (one `Decider`, plugins with uncalled parts refused). The change lands in five pieces, each a pull request of its own that leaves `main` safe; a sixth is a clean-up. Times are agent time, builds and tests included. What needs the owner or the clock is named apart.

| Piece | What works afterwards | Agent time | Needs the owner / waits |
|---|---|---|---|
| 1. Base and guards | A plugin can deny or tighten every request; names are reserved; a broken guard refuses and can be turned off | 75-100 min | none |
| 2. Kinds | The Tailscale example end to end on a Mac and on Linux without `cy-priv`; the app shows the plugin's words | 2.5-3 h, plus 45-60 min in `apps/` | he picks the look of the plugin's words from pictures before the app part is built, creates the OAuth client at Tailscale and installs the new app build; a real tailnet for the last check |
| 3. Brokers and asking for a job | A kind that keeps its credential (Hetzner); a plugin files a request for the job that called it | 75-90 min | a Hetzner token, if he wants that plugin |
| 4. Boxes with `cy-priv` | Guards and kinds on a NixOS box, under the plugin user | 2.5-3 h | each VM test run in CI takes about 20-30 min |
| 5. A plugin asks for itself | Requests with the role `plugin`, always the owner's | 90 min, plus 45 min in `apps/` | a new app build on his devices before it is useful |
| 6. Clean-up (recommended) | Protocol parts without a caller are gone | 45-60 min | none |

Piece 1 is the smallest that is useful and safe: it can only make answers stricter, it makes true what the README says about plugins, and it builds the one thing every later piece needs, installed plugins on the path of a request.

## Technical Decisions

### T1: Where guards are asked

- **Options considered**:
  - Inside `Decider::decide`, once per capability - no new call site, but a process round trip per capability and no view of the whole request.
  - A second step `Decider::review(&Review) -> Reviewed` after the per-capability decisions - one round trip, sees the request.
- **Choice**: `Decider::review`, called by `grant::request` and by `cy policy check` right after the loop over capabilities.
- **Rationale**: design D2; and both callers already share the `Decider`, so the check keeps equalling the grant (`plugin-guards`, "The check equals the grant").

### T2: How installed plugins reach the grant path

- **Options considered**:
  - Load them into the command's host runtime beside the built-in plugins - one runtime, but a plugin could then provide or inject a host service of that runtime.
  - Keep the separate `plugins::Session` and hand the grant code a narrow handle (`Parts`: the guards and the kinds) - two runtimes, no shared services.
- **Choice**: the separate session, opened by the commands that decide or run (`cy grant`, `cy axi request`, `cy policy check`, `cy run`, `cy grant end`, `cy gc`), with `Parts` passed in.
- **Rationale**: `plugin-boundary`, "Built-in names are reserved": the grant's host never sees a plugin's service.

### T3: Protocol version

- **Options considered**:
  - `cylinder-plugin/2` - clean, but every existing plugin (`axi`, the samples) must be touched.
  - Stay on `cylinder-plugin/1` with additions: a new method `guard/review`, new fields on `provider/issue` and `compensate`, a field on `command/run`.
- **Choice**: additions to `/1`.
- **Rationale**: a plugin that declares no new part is never sent a new message. The removals of piece 6 are the moment for `/2`.

### T4: Manifest shape of a kind

- **Options considered**:
  - A new top-level table `[kinds.<name>]` - a clean word, but two tables for one thing while `providers` exists.
  - Extend `[providers.<name>]` with `issue`, `revocable`, `secrets` and `[providers.<name>.access.<access>]`.
- **Choice**: extend `providers`.
- **Rationale**: the journal kind `<plugin>.<provider>.revoke`, the script keys `issue`/`revoke` and the samples keep working.

### T5: Effects of one run

- **Options considered**:
  - Intents on the grant's fiber with the run's id in the payload, and a new journal function that compensates by payload - a new function in `cylinder-core`.
  - A fiber of kind `run` per `cy run` that holds plugin access, whose record names the grant - uses `open_fiber` and `dispose_fiber` as they are.
- **Choice**: a `run` fiber. `cy run` disposes it at exit; `grant::end_with` disposes the open `run` fibers of the grant before the grant's own; its expiry is the grant's, so `cy gc` finds it.
- **Rationale**: `plugin-kinds`, "Access is handed out for one run", without touching the journal's core.

### T6: Where the plugin binding is stored

- **Options considered**:
  - A new column on `grants` - a migration.
  - A field `plugins` in the stored `Request` (name → version and tree hash), left out when empty.
- **Choice**: the field in `Request`.
- **Rationale**: no migration; grants without plugin capabilities serialize as before; an older `cy` refuses a record with the field (`deny_unknown_fields`), which is the safe side.

### T7: Words for a plugin capability

- **Options considered**:
  - Build the text in `grant::request` - prompt logic in two places.
  - `kernel::prompt::plain` takes a lookup of installed kinds and returns the text and its source.
- **Choice**: the lookup in `plain`, which returns `(text, Option<PluginRef>)`.
- **Rationale**: one function writes every capability text, so the prefix `Plugin <name>:` cannot be forgotten on one path.

### T8: Handing a secret to a plugin

- **Options considered**:
  - A second pipe (file descriptor) per call - keeps secrets out of the JSON stream, but scripts and the SDKs need new plumbing.
  - A field `secrets` in the call's parameters.
- **Choice**: the field; the host's log sink redacts it, and the conformance suite checks that a logged call never holds it.
- **Rationale**: one transport; the pipe is the plugin's only input anyway.

### T9: Counting what a plugin asks

- **Options considered**:
  - Count rows of `grants` - misses requests refused before they were stored.
  - A table `plugin_asks (plugin, at, capabilities_hash, outcome)`.
- **Choice**: the table, written in the transaction that stores or refuses.
- **Rationale**: `plugin-requests`, "Limits against flooding" counts refused ones, and "asking again after a no" needs the denied set.

### T10: The guard's time limit in the owner config

- **Options considered**:
  - In `[plugins.<name>.config]` - but that table is the plugin's own, checked against its manifest.
  - `guard_timeout = "5s"` in `[plugins.<name>]`, beside the pin.
- **Choice**: beside the pin, 1 to 30 seconds, default 5.
- **Rationale**: it is the host's setting about the plugin.

### T11: Starting a plugin under its own user on a box

- **Options considered**:
  - A transient systemd unit per call - isolation options for free, but slow and bound to systemd.
  - One more argument-less entry point, `cy-plugin-run`, reached by a sudo rule from `cylinder` to `cylinder-plugin`, which reads the plugin's name on standard input, clears the environment and starts the command in the stored tree.
- **Choice**: `cy-plugin-run`. `cy-priv` checks the tree hash before it calls it.
- **Rationale**: the same pattern as `cy-priv` itself (`linux-priv-boxes`), and it works in the VM tests as they are.

### T12: The sample for a real system

- **Options considered**:
  - A script plugin with `curl` - shortest, but JSON handling in `sh`.
  - A Python protocol plugin with the standard library only, tested against a fake Tailscale API.
- **Choice**: Python, in `plugins/samples/tailscale`, with a fake server in the test.
- **Rationale**: no dependency to install (installs run no plugin code), and it exercises secrets, variables and take-back.

## File / Module Layout

```
crates/cylinder-plugin-sdk/src/manifest.rs      (modified) [guard], ask, providers.*.access, issue, revocable, secrets; name rules
crates/cylinder-plugin-sdk/src/protocol.rs      (modified) guard/review; run, expires_at, secrets on provider/issue and compensate; holds on command/run
crates/cylinder-plugin-host/src/host.rs         (modified) call a guard with its own time limit; redact secrets in logs
crates/cylinder-plugin-conformance/src/lib.rs   (modified) scenarios for guards, kinds, secrets, limits
sdk/ts, sdk/python, plugins/samples/conformance-* (modified) the new handlers
plugins/samples/deploy-box-ssh/                 (modified) issue = "grant", access table
plugins/samples/tailscale/                      (new, piece 2) the kind of the example
plugins/samples/office-hours/                   (new, piece 1) a guard of twenty lines

src/plugins/mod.rs                              (modified) Parts; the bridge shrinks to render/output and state/changed; SECURITY_EVENTS removed
src/plugins/guards.rs                           (new) ask all guards, check and combine their answers
src/plugins/kinds.rs                            (new) the installed kinds, their words, issue and take-back, the checks on what they return
src/plugins/secrets.rs                          (new, piece 2) read the mapped secrets for one call, audit the hand-over
src/plugins/asks.rs                             (new, piece 3) filing for a job, the limits; piece 5: for itself
src/plugins/providers.rs                        (removed, piece 2) replaced by kinds.rs
src/plugins/trust.rs, cli.rs                    (modified) name rules; show guard, kinds and asking; disable/remove of a guard decided; expire requests on upgrade
src/scope.rs                                    (modified) Decider::review
src/grant/mod.rs                                (modified) review in request; no_provider; the binding; run fibers at end
src/grant/partial.rs                            (modified) plugin capabilities in an offer
src/kernel/mod.rs                               (modified) the policy service, PolicyDecide and the replacement guard go
src/kernel/prompt.rs                            (modified) plain with the kinds lookup; risk lines
src/delivery.rs                                 (modified) variables and files of plugin kinds, clash check
src/commands/run.rs, policy.rs                  (modified) issue and take back per run; guards in the check
src/approval/request.rs                         (modified) plugin, via_plugin, role
crates/cylinder-approval/                       (modified) contract 1.12 (piece 1) and 1.13 (piece 2) objects and vectors
crates/cylinder-hub/                            (modified) decided_by plugin, the new fields
src/privileged/                                 (modified, piece 4) guards and kinds in cy-priv; the plugin user's role
src/bin/cy-plugin-run.rs, nix/module.nix        (new / modified, piece 4)
apps/                                           (modified, pieces 2 and 5) the plugin tag, the words' style, the role
plugins/axi/                                    (modified) refusals by a plugin, plugin capabilities in results
SECURITY.md, README.md, docs/guide.md           (modified) each piece its part
openspec/changes/plugin-protocol/specs/…        (modified) the replaced requirements (see proposal)
openspec/changes/remote-approval/contract.md    (modified) 1.12 (piece 1), 1.13 (piece 2)
tests/plugin_guards.rs, plugin_kinds.rs, plugin_asks.rs (new)
tests/plugin_replace.rs                         (removed, piece 1)
```

## Data & Migrations

- `Request.plugins` (piece 2): no migration, see T6. Rollback: an older `cy` refuses to read grants that carry it; grants without plugin capabilities are untouched.
- Table `plugin_asks` (piece 3): `CREATE TABLE IF NOT EXISTS`, rows older than a day are deleted by `cy gc`. Rollback: the table is ignored.
- Journal: a new fiber kind `run`, no schema change. Rollback: an older `cy gc` disposes such fibers through the registered kinds, which exist only while the plugin is installed; so remove the plugin last.
- Owner config: `[plugins.<name>] guard_timeout`, `[plugins.<name>.secrets]`. Removed keys `[kernel] allow_policy_replacement`, `policy_provider`, `approvals_provider`: a config that still sets them is refused with a message that names the key and says it is gone (piece 1), so nobody believes a replacement is in force.
- Contract: 1.12 came with piece 1. Piece 2 adds 1.13 in `contract.md` and the copy the apps read, vectors `request-grant-plugin.json` and negative cases. Order of updates: hub, then boxes, then apps.
- Profiles that name a provider nobody stands behind: `cy doctor` lists them from piece 1 on; piece 2 refuses them.

## Build Steps

### Piece 1: base and guards

1. **Manifest and names** - `manifest.rs`, `trust.rs`: parse `[guard]`; refuse reserved and look-alike plugin names, provider names that do not start with the plugin's name, and host service names. Done: the manifest unit tests and `plugin_cli` cases for each refusal pass.
2. **The protocol call** - `protocol.rs`, `host.rs`, both SDKs, the conformance samples: `guard/review` with its own time limit. Done: the conformance suite passes for the native twin, TypeScript and Python.
3. **Asking and combining** - `src/plugins/guards.rs`, `src/scope.rs`: `Decider::review`; strictest level, shortest lifetime, reasons kept; a failure refuses. Done: `tests/plugin_guards.rs`.
4. **In the request** - `src/grant/mod.rs`, `src/commands/policy.rs`, `src/cli.rs`: open the session, call `review`, store and audit who denied or raised, the result texts and codes. Done: `cy grant` and `cy policy check` agree in the tests.
5. **Remove what a guard replaces** - `src/kernel/mod.rs`, `src/plugins/mod.rs`, `tests/plugin_replace.rs`, `tests/plugin_kernel.rs`: the `policy` service, `PolicyDecide` on the bridge, the replacement guard and its config keys, the three event names nothing fires. `never_called` keeps refusing capability providers until piece 2. Done: the suite is green and `grep` finds none of the names.
6. **Turning a guard off** - `trust.rs`, `cli.rs`, `src/cli.rs` (`cy doctor`): `disable` and `remove` of a plugin with a guard are decided as `cylinder:plugins/<name>#disable`; guards skip `cylinder:` capabilities; `disable` opens no plugin session and reads only the owner config, so it works with every guard broken and with the stored tree missing; the refusal and `cy doctor` print `cy plugin disable <name>` for each broken guard. Done: the scenarios of "A broken plugin refuses", "Only the owner turns a guard off" and "A guard can always be turned off" pass.
7. **Hub, axi, boxes** - `crates/cylinder-hub`, `plugins/axi`, `src/privileged/`: `decided_by: "plugin"`; a box with `cy-priv` refuses such plugins. Done: hub and axi tests named `plugin` pass.
8. **Words** - `SECURITY.md`, `README.md`, `docs/guide.md`, the `plugin-protocol` specs: what a guard is, the stop it can cause, how to turn it off, what is advisory on a Mac. Done: the commands in the guide run as written.

### Piece 2: kinds

1. **Manifest** - access entries, `issue`, `revocable`, `secrets`; text rules for words. Done: unit tests.
2. **Deciding** - `kinds.rs`, `prompt.rs`, `grant/mod.rs`: `no_provider`, `unknown_access`, the level rule, words, risk lines, the binding in `Request`. Done: `tests/plugin_kinds.rs`, cases named `decide`.
3. **Per grant** - move the present provider path to `kinds.rs` with `issue = "grant"`; adapt `deploy-box-ssh`. Done: `plugin_script` passes.
4. **Secrets** - `secrets.rs`: the mapping, the read, the audit record, redaction in logs. Done: cases named `secret`.
5. **Per run** - `commands/run.rs`, `delivery.rs`, `grant/mod.rs`: the `run` fiber, issue, the checks on what comes back, take-back at exit and at the grant's end, `end_incomplete`. Done: cases named `run`, including the killed run.
6. **Version binding** - check at issue and at each run; `upgrade`, `disable`, `remove` expire waiting requests. Done: both scenarios of "A request is bound to the plugin version".
7. **Partial and scopes** - `partial.rs`: plugin capabilities in an offer, `comes_along`. Done: cases named `partial`.
8. **Contract 1.13, hub, axi** - `plugin` on capabilities, vectors, grants and activity. Done: `positive_cases`, `negative_cases`, hub tests.
9. **The Tailscale sample** - `plugins/samples/tailscale` with a fake API in its test. Done: `cargo test --test plugin_kinds tailscale`.
10. **Apps** - first the owner picks the look of the plugin's words from two or three pictures of the real screens (design D9: he refused the first sketch), then that look is built. Done: his answer is recorded, and the apps' own tests pass against the new vector.
11. **Words** - guide (the example as a walk-through), `SECURITY.md`. Done: as above.

### Piece 3: brokers and asking for a job

1. `issue = "command"`: `command/run` carries what the caller's live grants hold of this plugin's kinds, checked by the host from the lease; secrets in the call. Done: both scenarios of "A kind can keep its credential to itself".
2. `ask = true`, the host call, `via_plugin`, the table `plugin_asks`, the limits. Done: `tests/plugin_asks.rs`, cases named `job`.
3. Contract (`via_plugin`), hub, axi, guide. Done: vectors and tests.

### Piece 4: boxes with cy-priv

1. `cy-plugin-run`, the user and the sudo rule in the NixOS module. Done: the VM test starts a sample plugin as `cylinder-plugin`.
2. Guards and kinds inside `cy-priv`; the plugin user's role (asks, never decides). Done: `tests/priv.rs` cases named `plugin`, VM test.
3. Installing through an owner-signed box request. Done: VM test.
4. Remove the refusal from piece 1 where the user exists. Done: both scenarios of "Plugins on a box with cy-priv".

### Piece 5: a plugin asks for itself

1. Requester `plugin`, always `strong`, never by a reason; limits. Done: `tests/plugin_asks.rs`, cases named `own`.
2. Using its grant through the host. Done: a sample plugin reads a file of a repository with it.
3. Contract (`requester.role: "plugin"`), hub, apps. Done: vectors, hub and app tests.

### Piece 6: clean-up

After piece 2 the protocol parts cylinder calls are: commands, the guard, kinds with their take-back step and compensators, `render/output`, `state`. Without a caller, and so deletable:

- Services a plugin provides, with the typed adapters and JSON proxies (`crates/cylinder-plugin-host/src/bridge.rs`, about 430 lines, most of it).
- `dispatch` of events by plugins, and listeners in `serial` and `parallel` mode on events cylinder never fires; `waterfall` stays only for `render/output`.
- Their halves in both SDKs, the conformance suite and the samples.
- Already gone in piece 1: `tests/plugin_replace.rs` (about 400 lines), the replacement guard and the `policy` service in `src/kernel/mod.rs` (about 120 lines), three event names. In piece 2: `src/plugins/providers.rs` (about 200 lines, replaced by `kinds.rs`).

The first three are deleted too (agreed on 2026-12-23): each is something plugins could do to each other and nothing in cylinder needs.

## Test Plan

Integration tests run the real `cy` with sample plugins, as `tests/plugin_cli.rs` does.

| Spec | Scenarios | Test |
|---|---|---|
| `plugin-boundary` | Shown before approval; A plugin without a part stays out; An upgrade that adds a kind | `tests/plugin_cli.rs` (`shows_guard_and_kinds`, `no_part_no_process`, `upgrade_shows_added_access`) |
| | A plugin calls its kind github; Every built-in name; A look-alike name; A host service | `manifest.rs` unit tests, `tests/plugin_cli.rs` (`reserved_names`) |
| | A looser answer changes nothing; An answer that names another capability; One guard cannot silence another | `tests/plugin_guards.rs` |
| | The same as a device; A guard gets no credential | `tests/plugin_guards.rs` (`request_shape`, `request_has_no_credential`) |
| | A kind is never asked for another kind; A kind gets one capability | `tests/plugin_kinds.rs` (`sees_only_its_own`) |
| | A reserved variable; A file outside the run's directory; An undeclared variable; Two capabilities, one variable | `manifest.rs` unit tests, `tests/plugin_kinds.rs` (`answer_checked`) |
| | A guard that hangs; A changed tree; The owner turns the guard off; An agent cannot turn a guard off with a reason; A guard is not asked about its own removal | `tests/plugin_guards.rs` (`broken_guard`) |
| | A guard with open effects; Every guard is broken; The plugin's files are gone; The exact command | `tests/plugin_guards.rs` (`disable_always_works`), `tests/plugin_cli.rs` (`doctor_names_broken_guard`) |
| | A kind that crashes | `tests/plugin_kinds.rs` (`run_crash_of_kind`) |
| | An upgrade between approval and issue; An upgrade under an active grant | `tests/plugin_kinds.rs` (`bound_to_version`) |
| | A box without the plugin user; A plugin cannot read cylinder's state; The plugin user cannot approve | `tests/priv.rs` (`plugin_*`), the NixOS VM test |
| | Said on a Mac | `tests/plugin_kinds.rs` (`advisory_warning`) |
| `plugin-guards` | every scenario | `tests/plugin_guards.rs`, one test per scenario; "On the phone" also in `crates/cylinder-approval/tests/vectors.rs`; "In the audit log" also in the hub's tests |
| `plugin-kinds` | An access without words; Words that are too long or not plain; Variables without a run | `manifest.rs` unit tests |
| | An access nobody declared; A kind that is not installed; A disabled plugin | `tests/plugin_kinds.rs` (`decide_*`) |
| | No rule; stricter; looser | `tests/plugin_kinds.rs` (`level_*`), `tests/policy_cli.rs` |
| | On the decision screen; Everywhere else; Misleading words stay marked; The plugin is named; What cannot be taken back | `tests/plugin_kinds.rs` (`words_*`), vector `request-grant-plugin.json` |
| | One of two left out; Only this run | `tests/plugin_kinds.rs` (`partial_*`, `once_*`) |
| | A run gets its variable; A second run gets its own; Nothing at rest; Taken back at exit; The run crashed | `tests/plugin_kinds.rs` (`run_*`) |
| | A deploy session | `tests/plugin_script.rs` |
| | A job with the capability; A job without it | `tests/plugin_kinds.rs` (`broker_*`) |
| | An unsigned secret; No job gets it; Handed over for one call; No mapping | `tests/plugin_kinds.rs` (`secret_*`) |
| | The other system does not answer | `tests/plugin_kinds.rs` (`end_incomplete`) |
| | Told the variable | `tests/plugin_kinds.rs`, `plugins/axi` tests |
| `plugin-requests` | every scenario | `tests/plugin_asks.rs`, one test per scenario; "The plugin user sends approve" in `tests/priv.rs` |
| Manual, with the owner | the Tailscale example against his tailnet, approved on the phone | task 2.12 |

## Verification

- `cargo fmt --check`: no output.
- `cargo clippy --all-targets -- -D warnings`: no warnings.
- `cargo test`: green, including `plugin_guards`, `plugin_kinds`, `plugin_asks`, the conformance suite and the vectors.
- `cy plugin schema` holds the guard and access types, and the generated SDK constants equal the checked-in files.
- The NixOS VM test in CI is green (piece 4).
- `openspec validate plugin-grants --strict`: valid.
- By hand, piece 1: install `plugins/samples/office-hours`, ask for a grant it refuses, read `refused by plugin office-hours`, turn it off with Touch ID, ask again.
- By hand, piece 2: the Tailscale example with the owner's tailnet; afterwards the key is gone in the Tailscale console and `cy audit` shows the whole story without a value.
