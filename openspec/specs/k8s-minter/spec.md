# k8s-minter Specification

## Purpose
Gives agents short-lived, view-only access to the owner's Kubernetes clusters while the only cluster credential a box keeps can do nothing except mint those view tokens, so cluster-admin never becomes root material on a box agents share.

## Requirements

### Requirement: Setup manifest
`cy k8s manifest <cluster>` SHALL print, without contacting any cluster, the RBAC objects for one namespace (default `cylinder`, set with `--namespace`): a service account `agent-viewer` bound to the built-in `view` cluster role, and a service account `cylinder-minter` bound to a role whose single rule allows only the `create` verb on `serviceaccounts/token` with resource name `agent-viewer`. The output SHALL contain no credential.

#### Scenario: Minter role is narrow
- **WHEN** the owner runs `cy k8s manifest prod-data --namespace ops`
- **THEN** the printed role for `cylinder-minter` in namespace `ops` has exactly one rule: API group `""`, resource `serviceaccounts/token`, resource name `agent-viewer`, verb `create`

#### Scenario: Applied manifest yields a minter that can only mint
- **WHEN** the manifest is applied to a test cluster and `kubectl auth can-i --list` runs with a `cylinder-minter` token
- **THEN** the only resource rule beyond the rules every authenticated user has is `serviceaccounts/token` `[agent-viewer]` `[create]`, and the minter cannot create a token for any other service account

### Requirement: Minter credential shape
`cy k8s import <cluster>` SHALL read a kubeconfig from stdin and refuse it, before any cluster call, unless its current context uses a static bearer token (no client certificate, exec or auth-provider plugin, basic auth, token file or impersonation) and an `https` server without `insecure-skip-tls-verify`.

#### Scenario: Unsupported credential shape
- **WHEN** the piped kubeconfig authenticates with an exec plugin or a client certificate
- **THEN** the import is refused and no rules review is requested

### Requirement: Minter permissions verified by the cluster
Before storing a credential, import SHALL request the cluster's rules review for it in the minter namespace, `kube-system` and `default`, and SHALL refuse it if any rule goes beyond the always-present self-review, trust-bundle read and discovery rules plus `create` on `serviceaccounts/token` for `agent-viewer`, if that minting rule is missing in the minter namespace, or if a review is incomplete. A refused credential SHALL leave nothing stored and SHALL keep any previously stored minter.

#### Scenario: Cluster-admin is refused
- **WHEN** the owner pipes a cluster-admin kubeconfig into `cy k8s import prod-data`
- **THEN** the command fails naming the extra permission, and no root file or record exists for `prod-data`

### Requirement: Minter stored as root material
An accepted minter SHALL be stored as a file readable only by its owner (0600) in a 0700 directory under the state directory, SHALL never be printed, and SHALL be recorded with an audit row `k8s.minter.import` in the same transaction as its record.

#### Scenario: Minter is accepted
- **WHEN** the owner pipes a `cylinder-minter` kubeconfig into `cy k8s import prod-data`
- **THEN** the command succeeds, the root file has mode 0600, an audit row `k8s.minter.import` exists, and the token appears in no output

### Requirement: Stored minter check
`cy k8s check <cluster>` SHALL re-run the rules review against the stored minter and report whether it is still narrow, exiting non-zero when it is broader than allowed, cannot mint, or cannot be checked.

#### Scenario: Minter broadened after import
- **WHEN** the cluster's owner later binds the minter to a broader role
- **THEN** `cy k8s check` reports the extra permission and exits non-zero

### Requirement: View kubeconfig
`cy k8s kubeconfig <cluster> --out <file>` SHALL decide `k8s:<cluster>#view` through the kernel and, on `auto`, mint an `agent-viewer` token with the stored minter and write a kubeconfig holding only that token, the minter's server and CA, and the minter namespace, with mode 0600. It SHALL print the file path and expiry and never the token, and SHALL record the mint as `k8s.view.mint` in the audit log. A cluster with no stored minter SHALL fail with a hint to import one.

#### Scenario: Auto view
- **WHEN** the owner policy makes `k8s:*#view` `auto` and the orchestrator runs `cy k8s kubeconfig prod-data --out ./kubeconfig`
- **THEN** the file exists with mode 0600, `kubectl auth can-i list pods` with it answers yes and `kubectl auth can-i get secrets` answers no

### Requirement: View verdicts other than auto
On `word` or `strong` the view command SHALL return pending (exit 3) and on `deny` it SHALL exit 4, minting nothing in either case.

#### Scenario: Not auto
- **WHEN** an owner rule makes `k8s:prod-data#view` `strong`
- **THEN** the command exits 3 and no token is minted

#### Scenario: Called from inside a grant
- **WHEN** a job runs the command and the owner's `auto` rule does not say `requester = "job"`
- **THEN** it exits 3, nothing is minted, and the hint says to run it outside `cy run` or to add such a rule

#### Scenario: Denied
- **WHEN** the owner policy makes `k8s:prod-data#view` `deny`
- **THEN** the command exits 4 and no token is minted

### Requirement: View token duration
The view token duration SHALL default to one hour, SHALL not exceed one hour or the lower `max_duration_secs` the owner configures for the `k8s` plugin, and SHALL be at least ten minutes; an out-of-range request SHALL be a usage error (exit 2).

#### Scenario: Duration above the maximum
- **WHEN** the caller asks for a two-hour token
- **THEN** the command exits 2 and mints nothing

### Requirement: Hermetic kubectl
Every `kubectl` call SHALL run with an explicit kubeconfig, a cylinder-private cache directory, user preference files (`kuberc`) disabled and an environment cleared except `PATH`, so the owner's `~/.kube/config`, `KUBECONFIG` and preferences are never read.

#### Scenario: Owner kubeconfig ignored
- **WHEN** `KUBECONFIG` points at another cluster while `cy k8s check` runs
- **THEN** kubectl is called with the stored minter only
