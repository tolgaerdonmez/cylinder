# Design

## Context

The cache uses one installation token per grant and owner. Minting currently always includes repositories. Grant issuance discovers installations only from repositories, and gh target selection falls back to the current repository before considering organization targets.

## Goals / Non-Goals

**Goals:** Enable organization-only and mixed grants; preserve repository-only downscoping and owner/account allowlisting; route explicit org endpoints reliably.

**Non-Goals:** Endpoint-level permission mediation, separate org/repo caches, changing user-token mode, registering runners, changing installed App permissions.

## Approach

Request owners comprise repository owners and parsed GitHub capability accounts, deduplicated case-insensitively. Repository coverage remains explicit. Issuance checks every repository as before, then resolves any remaining organization owner through `/orgs/<org>/installation` with the same numeric allowlist verification.

During app-bot minting, select only capabilities for the requested owner. Pass an optional repository slice: None when that owner has a capability whose resource has no slash, otherwise Some of its granted repo names. The mint request always includes permissions and includes repositories only for Some. Existing cache keys, sealing and compensators remain unchanged.

The shim extracts organization owners from relative gh api endpoints (with an optional leading slash), skipping known option values such as -X/--method. Explicit org targets precede repository inference and are checked against grant owners. Non-org invocations retain repository coverage checks and single-owner fallback.

## Design Decisions

Use one token per owner, rather than separate organization tokens: this matches the existing cache/journal lifecycle and the requested simplest design. A mixed owner's token can therefore access all installation repositories with its requested repo permissions; the shim and credential helper continue checking named repositories, but arbitrary token use is not endpoint mediated. Document this scope consequence.

## Risks / Trade-offs

- Omitting repositories broadens repo access for mixed grants within the installation. This is necessary for the single-token design; permissions remain limited per owner. Repository-only owners stay downscoped.
- Existing cached restricted tokens remain valid until remint; verification uses a fresh grant.
- Argument parsing must skip flag values so `gh api -X POST orgs/...` resolves the endpoint; regression tests cover both option orders and multiple owners.
