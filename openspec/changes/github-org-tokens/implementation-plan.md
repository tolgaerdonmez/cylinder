# Implementation Plan

## Technical Decisions

### D1: Optional repository restriction

- **Options considered**: Separate organization cache/token; omit repositories in the existing owner token.
- **Choice**: Optional repository restriction, chosen per owner from parsed capabilities.
- **Rationale**: Maintains one cache and one revocation path, while preserving repository-only downscoping.

### D2: Organization installation discovery

- **Options considered**: Require an unrelated repo capability; resolve the organization installation directly.
- **Choice**: GET /orgs/<org>/installation for owners not resolved through a granted repository.
- **Rationale**: Org-only grants must be independently usable and numeric account allowlisting must still hold.

## File / Module Layout

- src/grant/mod.rs (modified): capability-aware owner discovery and org-only issuance.
- src/github/mod.rs (modified): org installation lookup and optional repository restriction.
- src/cache.rs (modified): owner-local permission selection and mint scope.
- src/commands/gh.rs (modified): API endpoint parsing and organization target routing.
- tests/github.rs, tests/workspace.rs, tests/support/fake_github.rs (modified): mint bodies, org endpoint authorization, owner routing, allowlist and revocation coverage.
- README.md (modified): mixed-grant scope behavior.

## Data & Migrations

None - serialized grants/cache entries and journal effects are unchanged. Fresh grants avoid old restricted cached tokens during verification.

## Build Steps

1. Add org owner/installation support and retain per-repository coverage validation.
2. Make repository restriction optional; filter permissions by owner at mint time.
3. Parse explicit org API targets before cwd repository inference.
4. Add unit and fake-GitHub regressions, document scope.

## Test Plan

- Unit tests in gh and grant modules: org-only owners, case-insensitive deduplication, provider isolation, flag values and endpoint precedence/refusal.
- Fake GitHub tests: org-only and mixed mint bodies, per-owner scope/permissions, runner-groups access fails with repository-restricted tokens, allowlisting/installation errors, grant-end revocation.
- Existing repository downscoping and shim tests must pass unchanged.

## Verification

- cargo fmt --check: no formatting differences.
- cargo clippy --all-targets -- -D warnings: no warnings.
- cargo test: complete default workspace suite passes.
- npx -y @fission-ai/openspec@1.14.3 status --change github-org-tokens and validate github-org-tokens --strict: all artifacts present and valid.
- If cheap, use a locally built cy with a fresh `acme-runner-bootstrap` grant to GET orgs/acme/actions/runner-groups through `gh`. Never request runner registration tokens or create runners; report any environment limitation.

## Verification Results (2026-11-17)

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` passed using `nix shell nixpkgs#rustup -c`; 420 tests passed, zero failed or ignored.
- Unit and fake-GitHub regressions cover org-only and mixed grants, per-owner permission/repository scope, installation allowlisting, endpoint routing, and revocation.
- A locally built cy issued a fresh app-bot grant from `acme-runner-bootstrap` using an isolated copy of the App credentials and configuration. The read-only runner-groups attempt stopped at minting with GitHub 422, "The permissions requested are not granted to this installation."
- A read-only App-JWT inspection confirmed that the box App's installation on the organization lacks `organization_self_hosted_runners` in its permissions. Live runner-groups success requires the organization runner permission to be granted to this installation; no App settings were changed.
- The temporary grant was ended, scratch credential copies removed, and no runners or runner registration tokens were created. Evidence was kept outside the repository.
