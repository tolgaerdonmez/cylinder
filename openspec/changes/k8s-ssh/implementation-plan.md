# Implementation Plan

## Technical Decisions

### D1: How the minter is verified

- **Options considered**:
  - Parse `kubectl auth can-i --list` table output - human format, no stable schema.
  - Create a `SelfSubjectRulesReview` through `kubectl create --validate=false -f - -o json` - the same API `can-i --list` uses, structured JSON (`status.resourceRules`, `status.nonResourceRules`, `status.incomplete`).
- **Choice**: the rules review, for the minter namespace, `kube-system` and `default`.
- **Allowlist**: a resource rule passes if every (group, resource, verb) it expands to is in the baseline - `create` on `selfsubjectreviews` (`authentication.k8s.io`), `selfsubjectaccessreviews` and `selfsubjectrulesreviews` (`authorization.k8s.io`); `get`/`list`/`watch` on `clustertrustbundles` (`certificates.k8s.io`) - or it is exactly group `""`, resource `serviceaccounts/token`, resource names `["agent-viewer"]`, verbs `["create"]` (the minting rule). A non-resource rule passes if its verbs are only `get` and every URL is one of `/api`, `/api/*`, `/apis`, `/apis/*`, `/healthz`, `/livez`, `/readyz`, `/version`, `/version/`, `/openapi`, `/openapi/*`, `/.well-known/openid-configuration`, `/.well-known/openid-configuration/`, `/openid/v1/jwks`, `/openid/v1/jwks/`. Wildcards (`*`) in groups, resources, verbs or URLs never pass. The minting rule must appear in the minter namespace. `incomplete: true` fails.
- **Rationale**: K-6 acceptance (`auth can-i --list` shows only that verb), measured against a real 1.37 API server in the spike: these are exactly the rules an unprivileged service account has.

### D2: Kubeconfig handling

- **Options considered**:
  - A YAML parser dependency to read kubeconfigs.
  - Let `kubectl config view --raw -o json --kubeconfig <staging>` normalize the input (YAML or JSON) to JSON, and write our own kubeconfigs as JSON (kubectl reads JSON kubeconfigs).
- **Choice**: the second. The stdin bytes go to a 0600 staging file inside the k8s root directory (removed on every path), then `config view` resolves the current context; the stored root file is a normalized JSON kubeconfig with one cluster (`server`, `certificate-authority-data`, optional `tls-server-name`), one user (`token`) and one context carrying the namespace.
- **Rationale**: no new parser; the minter namespace travels with the credential; the root file is the single record kubectl needs.

### D3: Hermetic kubectl invocation

- **Options considered**:
  - Inherit the environment and pass `--kubeconfig`.
  - Clear the environment, keep `PATH`, set `HOME` to `<root>/home`, `KUBERC=off`, and pass `--kubeconfig=<file>` and `--cache-dir=<root>/cache` on every call.
- **Choice**: the second.
- **Rationale**: spec "Hermetic kubectl"; the owner's real `~/.kube/config` must never be touched, including by tests.

### D4: Token minting and the view kubeconfig

- **Options considered**:
  - The raw TokenRequest API through an HTTP client - a TLS and auth stack for one call.
  - `kubectl --namespace=<ns> create token agent-viewer --duration=<n>s -o json` - returns `status.token` and `status.expirationTimestamp`.
- **Choice**: kubectl; duration in seconds, default and maximum 3600 (`[plugins.k8s.config] max_duration_secs`, which may only lower it), minimum 600 (the API server's minimum). The view kubeconfig is written to a temporary file next to `--out` with mode 0600 and renamed over it.
- **Rationale**: one external tool already required on boxes that talk to clusters; atomic write keeps a reader from seeing a partial file.

### D5: Secret values in memory

- **Options considered**:
  - Plain `String`s.
  - A private `Token` newtype with no `Debug`/`Display`, exposing the value only to the code that writes a kubeconfig.
- **Choice**: the newtype (in `k8s.rs`; V2's `redact::Secret` can replace it when both land).
- **Rationale**: C-6 intent and N-4's planted-secret test; formatting a token by accident does not compile.

### D6: Key generation and file layout

- **Options considered**:
  - `ssh-keygen` subprocess.
  - The `ssh-key` crate (`PrivateKey::random(OsRng, Ed25519)`, OpenSSH encoding, SHA-256 fingerprints).
- **Choice**: the crate. The key directory is `[plugins.ssh-keys.config] dir`, else `$HOME/.ssh`; with neither, the plugin still starts and every key operation fails with that hint. Files `<dir>/cylinder_<box>_auth` and `<dir>/cylinder_<box>_signing` (+ `.pub`, comment `cylinder <box> auth|signing`); the private file is created with `create_new` and mode 0600, so an existing file is never overwritten; existing pairs are parsed and the `.pub` must match the private key.
- **Rationale**: report §8 names the crate; no external program; idempotent reuse per spec.

### D7: Registration through gh

- **Options considered**:
  - `gh ssh-key add` - no way to list with structured output or to learn the new key id.
  - `gh api` - `GET user/keys` and `GET user/ssh_signing_keys` with `--paginate`, `POST` with `-f title=… -f key=…`; JSON in and out.
- **Choice**: `gh api`; keys compared by algorithm and base64 key material (comment ignored). The `gh` program is `[plugins.ssh-keys.config] gh` (default `gh`) and runs with the inherited environment so the owner's login is used.
- **Rationale**: K-5 "registered once"; the stored GitHub ids let V6's `box remove` delete them later.

### D8: Strong gate and factor

- **Options considered**:
  - Build the passphrase factor here.
  - Reuse V4's convention: `cy` has no owner factor yet (V2 adds P-9), so the CLI returns pending; the library entry point takes an `Approval` and checks it with `Kernel::check_approval(Strong, …)`.
- **Choice**: the second; verdict = `max(kernel decision, strong)`; `deny` stays deny.
- **Rationale**: no duplicate of V2's factor code; registration with a factor is tested through the library.

### D9: Storage

- **Options considered**:
  - Core schema tables - couples cylinder concepts into the generic core.
  - Host tables created with `CREATE TABLE IF NOT EXISTS` inside the write transaction, as V4's `policy_acceptance`.
- **Choice**: `k8s_minter (cluster PK, namespace, server, imported_at)` and `ssh_key_registration (box, purpose, fingerprint, github_id, title, status, factor, registered_at; PK box+purpose)`; audit kinds `k8s.minter.import`, `ssh-keys.register`.
- **Rationale**: A-1 (audit in the same transaction); readers treat a missing table as empty.

### D10: Exit codes

- **Options considered**:
  - Map every refusal to 1.
  - C-1's codes: pending 3, denied 4, usage 2 for an out-of-range duration.
- **Choice**: C-1's codes for the new commands.
- **Rationale**: orchestrators branch on them.

## File / Module Layout

- `src/k8s.rs` (new): manifest, kubectl runner, kubeconfig normalization, rules allowlist, import/check/mint, `k8s` plugin and service.
- `src/sshkeys.rs` (new): box name, key generation/reuse, gh runner, registration with store and audit, `ssh-keys` plugin and service.
- `src/plugins.rs` (modified): register both plugins; intercept `k8s` with `root = <state>/root/k8s`; accessors.
- `src/policy.rs` (modified): built-in config enables `k8s` and `ssh-keys`.
- `src/main.rs` (modified): `cy k8s manifest|import|check|kubeconfig`, `cy ssh-keys generate|register`.
- `src/lib.rs` (modified): modules.
- `Cargo.toml` (modified): `ssh-key`, `rand_core`.
- `tests/k8s.rs` (new): fake-kubectl tests for every k8s scenario.
- `tests/k8s_apiserver.rs` (new): real local API server test, run when `CYLINDER_TEST_KUBE_BIN` names a directory with `etcd`, `kube-apiserver` and `kube-controller-manager` (only its `clusterrole-aggregation` controller runs, because the built-in `view` role is aggregated); skipped otherwise, so the nix sandbox build passes.
- `tests/ssh_keys.rs` (new): generation, pending gate, registration with a fake gh.
- `tests/fake/mod.rs` (new): shell-script fakes for `kubectl` and `gh`.

## Data & Migrations

- Two host tables, created on first write; no core schema change; rollback = drop the tables and remove `<state>/root/k8s/`.

## Build Steps

1. Dependencies and plugin skeletons - `Cargo.toml`, `src/lib.rs`, `src/plugins.rs`, `src/policy.rs` - `cy doctor` lists `k8s` and `ssh-keys` as active.
2. k8s manifest, kubectl runner, normalization and allowlist - `src/k8s.rs` - unit tests for the allowlist and manifest pass.
3. k8s import/check/kubeconfig and CLI - `src/k8s.rs`, `src/main.rs` - `tests/k8s.rs` passes.
4. Real API server test - `tests/k8s_apiserver.rs` - passes locally with the nix-built `etcd` 3.6 and Kubernetes 1.37 binaries.
5. ssh-keys generation, gate, registration and CLI - `src/sshkeys.rs`, `src/main.rs` - `tests/ssh_keys.rs` passes.

## Test Plan

- `tests/k8s.rs` (integration, fake kubectl): manifest narrow role ("Minter role is narrow"); cluster-admin refused and nothing stored ("Cluster-admin is refused"); minter accepted, 0600, audit row, token absent from stdout/stderr ("Minter is accepted"); exec and client-cert kubeconfigs refused before any review call ("Unsupported credential shape"); broadened minter fails `check` ("Minter broadened after import"); `KUBECONFIG` set to a decoy is never used ("Owner kubeconfig ignored"); auto view writes 0600 file without printing the token ("Auto view", file part); no rule → exit 3, no mint ("Not auto"); deny → exit 4 ("Denied"); 7200 s → exit 2 ("Duration above the maximum").
- `k8s.rs` unit tests: allowlist accepts the spike's minter review, rejects `*` rules, extra verbs, extra resource names, unknown URLs and incomplete reviews.
- `tests/k8s_apiserver.rs` (end to end, real API server): apply the printed manifest as admin; `kubectl auth can-i --list` with the minter shows only the minting rule beyond the baseline, and minting for `cylinder-minter` is forbidden ("Applied manifest yields a minter that can only mint"); `cy k8s import` refuses the admin kubeconfig and accepts the minter; `cy k8s kubeconfig` produces a kubeconfig that can list pods but not get secrets ("Auto view").
- `tests/ssh_keys.rs`: first run and invalid box name ("First run", "Invalid box name"), second run ("Second run"), outputs without private keys ("Output has no private key"); no factor → exit 3 and the fake gh never runs ("No factor on the box"); owner `auto` rule still pending ("Owner rule cannot loosen it"); library registration with a factor against the fake gh: two creations with only public keys ("Fresh registration with a fake gh") and two audit rows with key ids ("Audited"); second registration and hand-added keys make no creation ("Already registered").
- Planted-secret check (N-4): the k8s tests assert the minter and view tokens never appear in any output; the ssh-keys tests assert no private key appears in output or in what the fake gh received.

## Verification

- `cargo fmt --check` - no diff.
- `cargo clippy --all-targets -- -D warnings` - no warnings.
- `cargo test` - all suites pass (the API server test reports skipped).
- `CYLINDER_TEST_KUBE_BIN=<dir with etcd, kube-apiserver, kube-controller-manager> cargo test --test k8s_apiserver -- --nocapture` - passes.
- `nix build` - the package builds and its sandboxed test run passes.
- `openspec validate k8s-ssh --strict` - valid.
