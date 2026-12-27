# github-org-access Specification

## Purpose
Make organization-scoped GitHub capabilities usable through installation tokens and route gh organization API requests to the granted account.

## Requirements

### Requirement: Organization-capable owner tokens

For app-bot grants, cylinder SHALL omit the repositories restriction when minting for an owner with a GitHub capability whose resource is that owner without a repository segment. Cylinder SHALL retain repository restrictions for repository-only owners, request only that owner's capability permissions, and seal and revoke minted tokens through the existing grant lifecycle.

#### Scenario: Mixed organization and repository grant
- **WHEN** a grant has github:acme#organization-self-hosted-runners=write and github:acme/app#metadata=read
- **THEN** acme's token mint body omits repositories and includes organization_self_hosted_runners=write and metadata=read

#### Scenario: Other owner stays restricted
- **WHEN** that grant also includes github:other/site#contents=read
- **THEN** other's mint includes repositories [site] and contents=read without acme's permissions

#### Scenario: Repository-only grant
- **WHEN** a grant includes only repository GitHub capabilities for an owner
- **THEN** its mint includes exactly the granted repositories for that owner

#### Scenario: Organization token lifecycle
- **WHEN** a grant with a minted organization-capable token ends
- **THEN** cylinder revokes that token through its journaled compensator

### Requirement: Organization-only installation validation

Cylinder SHALL resolve installations for org-only grant owners and verify their configured numeric account allowlist before issuing usable credentials. It SHALL retain coverage checks for all explicitly granted repositories.

#### Scenario: Org-only installation
- **WHEN** an allowlisted organization has an App installation and an org-only grant is issued
- **THEN** cylinder records that installation and can mint a usable owner token

#### Scenario: Missing or disallowed installation
- **WHEN** an org-only owner is absent from the allowlist, has a mismatching installation account id, or has no installation
- **THEN** grant issuance fails with a structured error

### Requirement: Organization gh owner resolution

Grant owners SHALL include organization-only GitHub capabilities, exclude other providers, and deduplicate accounts case-insensitively. An explicit gh api orgs/<org>/... endpoint SHALL select its granted owner before current repository context; an ungranted owner SHALL be refused. Single-owner fallback SHALL work outside a repository for org-only grants.

#### Scenario: Org-only fallback
- **WHEN** an org-only single-owner grant invokes gh outside a repository without an explicit owner
- **THEN** the shim resolves that organization

#### Scenario: Explicit organization endpoint
- **WHEN** gh api targets orgs/acme/actions/runner-groups, including with -X or --method before the endpoint and with multiple grant owners or a different cwd repository
- **THEN** the shim selects acme and serves its owner token

#### Scenario: Ungranted organization
- **WHEN** an explicit organization endpoint names an owner outside the grant
- **THEN** the shim refuses before executing gh or minting a token
