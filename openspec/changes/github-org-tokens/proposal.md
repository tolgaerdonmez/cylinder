# Proposal

## Why

Organization runner permissions are unusable: repository-restricted installation tokens cannot call organization endpoints, and org-only grants have neither a shim owner nor an installation lookup.

## What Changes

- Count organization GitHub capabilities when resolving grant owners.
- Resolve explicit `gh api orgs/<org>/...` targets before repository context, rejecting owners outside the grant.
- Look up and allowlist installations for org-only grants.
- Keep one token per grant/owner; omit repository restriction only for owners carrying organization capabilities, and restrict permissions to that owner's capabilities.
- Preserve repository coverage checks, repository-only downscoping, cache, journal and revocation behavior.

## Capabilities

### New Capabilities

- `github-org-access`: Organization-capable grant token scope, installation lookup and gh owner routing.

### Modified Capabilities

None. Existing GitHub specifications remain in the unarchived github-slice change rather than openspec/specs.

## Impact

Changes grant owner discovery and issuance, the token cache mint arguments, GitHub installation lookup/minting, and gh routing. Adds unit and fake-GitHub regression coverage. No dependencies or storage migrations.
