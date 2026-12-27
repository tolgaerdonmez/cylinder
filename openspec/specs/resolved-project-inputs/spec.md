# resolved-project-inputs Specification

## Purpose
Makes sure every project file that affects a policy decision comes from a default-branch commit cylinder resolves itself, so no worktree ref, branch or local edit an agent controls can change a decision.

## Requirements

### Requirement: Inputs come from a resolved default-branch commit
`cy` SHALL read a project's `.cylinder/policy.toml` and `.cylinder/cylinder.toml` only from the head commit of the project's default branch, as resolved by the `project-source` service. The default source SHALL ask the project's canonical URL for its default branch, fetch that branch into a cylinder-private bare repository in the state directory and read the files from the fetched commit.

#### Scenario: Worker branch has no effect
- **WHEN** a worker commits a looser `.cylinder/policy.toml` on its branch, pushes that branch and runs `cy policy check` from its worktree
- **THEN** the verdict is the one given by the default branch's policy

#### Scenario: Moving the local origin ref has no effect
- **WHEN** a worker points `refs/remotes/origin/main` of its clone at a commit with a looser policy
- **THEN** the verdict is unchanged

### Requirement: Canonical URL and file kinds
The canonical URL SHALL be the owner config's `[projects."owner/repo"] url`, else `https://github.com/owner/repo.git`. A missing file SHALL read as absent; a file that is not a regular blob (for example a symlink) SHALL be an error.

#### Scenario: Symlinked policy file
- **WHEN** the default branch's `.cylinder/policy.toml` is a symlink
- **THEN** resolution fails and decisions for that project are `deny`

### Requirement: The caller's repository and environment are ignored
Resolution SHALL NOT depend on the current directory, on the worktree's remotes or refs, or on inherited `GIT_*` environment variables, and SHALL never prompt for credentials.

#### Scenario: Hostile git environment ignored
- **WHEN** `cy policy check` runs with `GIT_DIR` pointing at the worker's repository and `GIT_CONFIG_*` variables that rewrite the canonical URL
- **THEN** the verdict is the one given by the canonical default branch

### Requirement: Offline fallback is the last resolved commit
When the canonical URL cannot be reached, resolution SHALL fall back to the last commit fetched into the private store and mark the result stale; with no fetched commit it SHALL fail, and every decision for that project SHALL then be denied.

#### Scenario: Unreachable remote with a cached commit
- **WHEN** the canonical URL is unreachable after one successful resolution
- **THEN** the previous commit's files are used and the status says the inputs are stale

#### Scenario: Unreachable remote without a cached commit
- **WHEN** the canonical URL is unreachable and nothing was fetched before
- **THEN** decisions for that project are `deny` and the reason names the fetch failure

### Requirement: Time limits for fetching
A remote that does not say within 5 seconds where its default branch is SHALL count as unreachable, and so SHALL a changed branch that is not downloaded within 20 seconds after that; git and its helpers SHALL then be stopped. An unchanged branch SHALL NOT be downloaded again. A command that needs several projects SHALL resolve them at the same time.

#### Scenario: Remote hangs
- **WHEN** the remotes of four projects accept the connection and never answer
- **THEN** the command goes on after about 5 seconds, with the last fetched commit of each project that has one

### Requirement: Replaceable source
The project source SHALL be a service named `project-source`, so a plugin can provide another source (for example the GitHub API) without changing the kernel.

#### Scenario: Custom source
- **WHEN** a plugin provides `project-source` returning fixed file contents
- **THEN** decisions for that project use those contents
