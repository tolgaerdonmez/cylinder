# Tasks

Each numbered group is one piece of implementation-plan.md and one pull request. D8 and D9 are answered (2026-12-23). Before task 2.4 starts, the card `cylinder-plugin-secrets` (D7) must be answered; the rest of group 2 does not wait for it. So group 2 is two pull requests: the first without 2.4, without the run of the sample through `cy` (2.9) and without the step of the walk-through that says where the secret goes (2.11), the second with these three.

## 1. Base and guards

- [x] 1.1 Parse `[guard]` in the manifest and refuse reserved and look-alike plugin names, provider names that do not start with the plugin's name, and host service names; verify the manifest unit tests and `cargo test --test plugin_cli reserved_names` pass
- [x] 1.2 Add `guard/review` to the protocol, the host (own time limit) and both SDKs; verify the conformance suite passes for the native twin, TypeScript and Python
- [x] 1.3 Add `src/plugins/guards.rs` and `Decider::review` (strictest level, shortest lifetime, a failure refuses); verify `cargo test --test plugin_guards` passes, one test per scenario of `plugin-guards`
- [x] 1.4 Call `review` from `cy grant`, a job's request and `cy policy check`; store and audit who denied or raised; add `grant.denied_by_plugin` and `grant.plugin_failed`; verify the check and the grant agree in `plugin_guards`
- [x] 1.5 Remove the `policy` service, `PolicyDecide` on the bridge, the replacement guard with its three config keys (a config that sets one is refused by name), the event names nothing fires, and `tests/plugin_replace.rs`; verify `cargo test` is green and `grep` finds none of the names
- [x] 1.6 Decide `cy plugin disable` and `remove` of a plugin with a guard as `cylinder:plugins/<name>#disable`, never ask guards about `cylinder:` capabilities, let `disable` work without starting or reading any plugin (every guard broken, files missing), and give the exact command in the refusal and in `cy doctor`; verify the scenarios of "A broken plugin refuses", "Only the owner turns a guard off" and "A guard can always be turned off" pass
- [x] 1.7 Report `decided_by: "plugin"` in the hub and in `cy axi`; refuse plugins with a guard or a kind on a box with `cy-priv`; list profiles nobody stands behind in `cy doctor`; verify the hub, axi and priv tests named `plugin` pass
- [x] 1.8 Add the sample `plugins/samples/office-hours`, update `SECURITY.md`, the README, the guide and the replaced requirements in `openspec/changes/plugin-protocol`; verify the guide's commands run as written and `openspec validate plugin-protocol --strict` passes
- [x] 1.9 Ask the guards in `cy k8s kubeconfig` (view and role), shorten the token, audit a refusal, and name the places that do not ask in `SECURITY.md` and the guide; verify the guard tests in `cargo test --test k8s` pass

## 2. Kinds

- [x] 2.1 Parse access entries, `issue`, `revocable` and `secrets`; verify the manifest unit tests pass, including the text rules for words
- [x] 2.2 Add `src/plugins/kinds.rs`: `grant.no_provider`, `grant.unknown_access`, the level rule, words with `Plugin <name>:`, risk lines, the binding in `Request`; verify `cargo test --test plugin_kinds decide level words` pass
- [x] 2.3 Move the present provider path to `issue = "grant"`, adapt `deploy-box-ssh`, delete `src/plugins/providers.rs`; verify `cargo test --test plugin_script` passes
- [ ] 2.4 Add `src/plugins/secrets.rs`: the mapping in the owner config, the read through the secrets service, the audit record, redaction in logs, and lift the refusal of a kind that names a secret (`never_called`, with its words in the guide, `SECURITY.md`, the sample and `plugin-protocol`); verify `cargo test --test plugin_kinds secret` passes
- [x] 2.5 Issue per run in `cy run` (the `run` fiber, the checks on what comes back, variables and files), take back at exit, at the grant's end and in `cy gc`; verify `cargo test --test plugin_kinds run answer_checked end_incomplete` pass, including the killed run
- [x] 2.6 Check the binding at issue and at each run, and expire waiting requests on `upgrade`, `disable` and `remove`; verify `cargo test --test plugin_kinds bound_to_version` passes
- [x] 2.7 Offer plugin capabilities in a partial approval and for `once` and `job`; verify `cargo test --test plugin_kinds partial once` pass
- [x] 2.8 Add contract 1.13 (`prompt.capabilities[].plugin`, on top of the 1.12 of piece 1) to both contract files, the objects, the vector `request-grant-plugin.json`, the hub and `cy axi`; verify `positive_cases`, `negative_cases` and the hub's tests pass
- [ ] 2.9 Add `plugins/samples/tailscale` with a fake Tailscale API in its test; verify `cargo test --test plugin_kinds tailscale` passes
- [ ] 2.10 Ask the owner how the plugin's words look on the decision screen, with two or three pictures of the real iPhone and Mac screens in the apps' own style (he refused the first sketch: a coloured tag and coloured, slanted words); then build the look he picks; verify his answer is recorded and the apps' tests pass against the new vector
- [ ] 2.11 Write the example as a walk-through in the guide and the limits in `SECURITY.md`; say the advisory warning on such grants and in `cy doctor`; verify `cargo test --test plugin_kinds advisory_warning` passes
- [ ] 2.12 Try the Tailscale example with the owner on his tailnet; verify the phone shows the plugin's words, the run gets `TS_AUTHKEY`, and the key is gone at Tailscale afterwards

## 3. Brokers and asking for a job

- [ ] 3.1 Add `issue = "command"`: `command/run` carries what the caller's live grants hold, checked by the host, and the mapped secrets; verify `cargo test --test plugin_kinds broker` passes
- [ ] 3.2 Add `ask = true`, the host call that files a request for the calling job, `via_plugin`, the table `plugin_asks` and the limits; verify `cargo test --test plugin_asks job` passes
- [ ] 3.3 Add `requester.via_plugin` to the contract, the hub, `cy axi` and the guide; verify the vectors and the hub's tests pass

## 4. Boxes with cy-priv

- [ ] 4.1 Add `cy-plugin-run`, the user `cylinder-plugin` and its sudo rule to the NixOS module; verify the VM test starts a sample plugin as that user and that it cannot read cylinder's state
- [ ] 4.2 Ask guards and issue kinds inside `cy-priv`, and give the plugin user a role that asks and never decides; verify `cargo test --test priv plugin` and the VM test pass
- [ ] 4.3 Install, upgrade and disable plugins on such a box through an owner-signed box request; verify the VM test installs the Tailscale sample that way
- [ ] 4.4 Lift the refusal of task 1.7 where the plugin user exists and update `SECURITY.md` (what is enforced there); verify both scenarios of "Plugins on a box with cy-priv" pass

## 5. A plugin asks for itself

- [ ] 5.1 Add the requester `plugin`: always `strong`, never decided by a reason, with the limits; verify `cargo test --test plugin_asks own` passes
- [ ] 5.2 Let a plugin use its own grant through the host only; verify a sample plugin reads a repository file with it and gets nothing of another grant
- [ ] 5.3 Add `requester.role: "plugin"` to the contract, the hub and the apps; verify the vectors, the hub's and the apps' tests pass, and that an old app offers deny only

## 6. Clean-up

- [ ] 6.1 Remove services provided by plugins, plugin `dispatch`, and `serial` and `parallel` listeners from the host, the SDKs, the conformance suite and the samples, as `cylinder-plugin/2`; verify `cargo test` is green and `cy axi` still works

## 7. Integration

- [ ] 7.1 Run the full suite, clippy, the format check and the VM test in CI after each piece; verify they are green
- [ ] 7.2 Run `openspec validate plugin-grants --strict`; verify it is valid
