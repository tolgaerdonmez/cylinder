# git-integration Specification

## Purpose
Lets git inside a grant's workspace push to the granted repositories with the grant's short-lived token, without touching repository files, and names the acting agent on every commit.

## Requirements

### Requirement: Environment-only git configuration
The workspace SHALL configure git only through `GIT_CONFIG_COUNT`/`GIT_CONFIG_KEY_*`/`GIT_CONFIG_VALUE_*`: reset inherited credential helpers, set the cylinder helper only as `credential.<github-url>.helper` with `useHttpPath = true`, rewrite `git@<host>:` remotes to HTTPS, set the developer's identity and, when configured, ssh signing with the box's agent key. It SHALL set `GIT_TERMINAL_PROMPT=0`. No file in the repository SHALL be written.

#### Scenario: No repository files touched
- **WHEN** a worker clones, commits and pushes inside the workspace environment
- **THEN** the repository's `.git/config` has no cylinder entry

### Requirement: Host- and path-scoped credential helper
`cy git-credential get --grant <id>` SHALL answer only for the configured GitHub host and only for repositories the grant covers, selecting the token by the path's owner. It SHALL print nothing for any other host or repository, refuse an inactive or expired grant, and never prompt.

#### Scenario: Other host
- **WHEN** git asks for `https://example.com/acme/app.git`
- **THEN** the helper prints nothing

#### Scenario: Two owners
- **WHEN** an `app-bot` grant covers repositories of two owners
- **THEN** each owner's path gets its own installation's token

#### Scenario: Revoked grant fails fast
- **WHEN** the grant has been ended and git pushes
- **THEN** the push fails without a prompt

### Requirement: Transparent re-mint
The helper SHALL return the cached token while more than 10 minutes remain and mint a new one otherwise, so long-running work keeps pushing without anyone.

#### Scenario: Three pushes, two mints
- **WHEN** a worker pushes three times through a local git HTTP server, the third after the cached token was forced near expiry
- **THEN** all three pushes succeed and exactly two tokens were minted

### Requirement: Agent named on every commit
The workspace's `prepare-commit-msg` hook SHALL add an `Agent: <job> (<harness>, <box>)` trailer to every commit message, and the author and committer name SHALL be `<developer name> (agent: <job>)` with the developer's email. The workspace hooks SHALL then run the repository's own hook of the same name (from the repository's own `core.hooksPath` or `.git/hooks`), so hook managers keep working.

#### Scenario: Commit with -m
- **WHEN** a worker commits with `git commit -m msg`
- **THEN** the commit has the `Agent:` trailer and the agent author name with the developer's email

#### Scenario: Husky-style repository hook
- **WHEN** the repository sets `core.hooksPath` to its own directory with a `pre-commit` hook
- **THEN** that hook still runs

#### Scenario: Repository without hooks
- **WHEN** the repository has no hooks
- **THEN** commits succeed with the trailer

### Requirement: Pushed SHAs in audit
The workspace's `pre-push` hook SHALL record each pushed ref and SHA for the grant, and ending the grant SHALL write them into its audit record.

#### Scenario: SHAs listed at end
- **WHEN** a worker pushes a commit and the grant is ended
- **THEN** the end audit record lists that commit's SHA
