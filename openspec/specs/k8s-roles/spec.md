# k8s-roles Specification

## Purpose
Lets an agent control runs on a cluster (pods, jobs, logs, port-forwards) through owner-declared named roles that the cluster itself proves narrow, while the only credential a box keeps still cannot do more than mint the declared tokens.

## Requirements

### Requirement: Role declarations
The owner SHALL declare roles under `[plugins.k8s.config.roles.<name>]`, each with a `namespace` and a non-empty list of `rules`, each rule naming `api_groups`, `resources`, `verbs` and optionally `resource_names`. A role name SHALL be a DNS label of at most 57 characters and not `view`, `viewer` or `cluster-admin`; the namespace SHALL be a DNS label other than `kube-system`.

#### Scenario: Valid declaration
- **WHEN** the owner declares `dagster-operator` in namespace `dagster` with rules on `pods`, `pods/log`, `pods/portforward` and `batch` `jobs`
- **THEN** `cy k8s manifest acme-data` prints the role's service account, `Role` and `RoleBinding`

### Requirement: Role namespace apart from the minter
A role whose namespace is the minter namespace SHALL be refused by `cy k8s manifest`, `cy k8s import` and `cy k8s kubeconfig --role` with a usage error (exit 2), because pods started there could run as the minter.

#### Scenario: Role in the minter namespace
- **WHEN** a role is declared in namespace `cylinder` and the owner runs `cy k8s manifest acme-data` with the default minter namespace `cylinder`
- **THEN** the command exits 2 naming the role

### Requirement: Narrow declarations only
A declaration SHALL be a config error, located by file, when any rule uses `*`, names `secrets` or a `secrets/…` subresource, names `serviceaccounts/token`, names `roles`, `rolebindings`, `clusterroles` or `clusterrolebindings`, or uses the verbs `escalate`, `bind` or `impersonate`.

#### Scenario: Secrets in a role
- **WHEN** a role rule lists `secrets` among its resources
- **THEN** every `cy k8s` command, `manifest` included, fails with a config error naming the role and mints nothing

### Requirement: Role manifest
`cy k8s manifest <cluster>` SHALL print, for each declared role, a service account `agent-<role>` in the minter namespace, a `Role` `cylinder-<role>` in the role's namespace holding exactly the declared rules, and a `RoleBinding` `cylinder-<role>` binding them; the minter role's single rule SHALL list `agent-viewer` followed by every `agent-<role>` as resource names. Without declared roles the output SHALL be unchanged.

#### Scenario: Manifest with a role
- **WHEN** `dagster-operator` is declared and the owner runs `cy k8s manifest acme-data`
- **THEN** the minter rule's resource names are `agent-viewer` and `agent-dagster-operator`, and a `Role` `cylinder-dagster-operator` in namespace `dagster` has exactly the declared rules

### Requirement: Minter limited to declared roles
Import and check SHALL accept a token-minting rule only for `agent-viewer` and the service accounts of declared roles; a minter that can create tokens for any other service account SHALL be refused, and nothing SHALL be stored.

#### Scenario: Undeclared service account
- **WHEN** the minter can create tokens for `agent-viewer` and `agent-admin`, and no role `admin` is declared
- **THEN** `cy k8s import` fails naming the extra rule and stores nothing

### Requirement: Roles verified by the cluster
For each declared role the minter can mint, import and check SHALL mint a short token for `agent-<role>` and request the cluster's rules review with it in the role namespace, the minter namespace, `kube-system` and `default`. The role passes only when every rule in the role namespace is covered by its declared rules, every rule elsewhere is the always-present baseline, and no review is incomplete.

#### Scenario: Role broader than declared
- **WHEN** `agent-dagster-operator` can also `get` `configmaps` in `dagster`, which the declaration does not list
- **THEN** `cy k8s import` fails naming the role and the extra permission, and no minter is stored

### Requirement: Broad roles refuse the minter
A role that does not pass its review SHALL refuse the import, storing nothing and keeping any previous minter, and SHALL make `cy k8s check` exit non-zero. A declared role the minter cannot mint SHALL be reported as not set up and SHALL not fail either command.

#### Scenario: Role not applied yet
- **WHEN** a role is declared but the minter cannot create its tokens
- **THEN** import succeeds and reports the role as not set up

#### Scenario: Role widened after import
- **WHEN** the role's binding gains a permission after import
- **THEN** `cy k8s check` reports the extra permission and exits non-zero

### Requirement: Role kubeconfig
`cy k8s kubeconfig <cluster> --role <name> --out <file>` SHALL decide `k8s:<cluster>#<name>` through the kernel and, on `auto`, mint an `agent-<name>` token and write a kubeconfig holding only that token, the minter's server and CA, and the role namespace, with mode `0600`. It SHALL print the path and expiry, never the token, and SHALL record an audit row `k8s.role.mint` naming the cluster, role and expiry.

#### Scenario: Auto role
- **WHEN** the owner policy makes `k8s:acme-data#dagster-operator` `auto`
- **THEN** the written kubeconfig uses `agent-dagster-operator`, defaults to namespace `dagster`, has mode `0600`, and an audit row `k8s.role.mint` exists

### Requirement: Minted role tokens verified before writing
Before writing a role kubeconfig, the command SHALL run the role's rules review with the freshly minted token and SHALL write the file only when the review passes; otherwise it SHALL fail naming the extra permission and leave no file. An undeclared role SHALL be a usage error (exit 2) that mints nothing.

#### Scenario: Minted token broader than declared
- **WHEN** the role's binding was widened after import
- **THEN** the command fails naming the extra permission and no file exists at `--out`

#### Scenario: Unknown role
- **WHEN** the caller asks for `--role admin` and no such role is declared
- **THEN** the command exits 2 and mints nothing

### Requirement: Policy tier per role
A role's verdict SHALL come from the rule layers for `k8s:<cluster>#<role>` like any capability: with no matching rule it is `strong`; `word` or `strong` SHALL return pending (exit 3) and `deny` SHALL exit 4, minting nothing in either case.

#### Scenario: No rule for the role
- **WHEN** the owner policy has no rule matching `k8s:acme-data#dagster-operator`
- **THEN** the command exits 3 and no token is minted

### Requirement: View unchanged
`cy k8s kubeconfig` without `--role`, or with `--role view`, SHALL behave exactly as the view kubeconfig of `k8s-minter`: capability `k8s:<cluster>#view`, an `agent-viewer` token, the minter namespace, and no rules review of the minted token.

#### Scenario: View with roles declared
- **WHEN** roles are declared and the caller runs `cy k8s kubeconfig acme-data --out ./view`
- **THEN** the written kubeconfig uses `agent-viewer` in the minter namespace
