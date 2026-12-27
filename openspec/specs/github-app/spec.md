# github-app Specification

## Purpose
Gives each box its own GitHub App identity and turns it into short-lived, narrowly scoped GitHub credentials for grants, shown on GitHub as the developer acting through that box's App.

## Requirements

### Requirement: One App per box
Each box SHALL hold the credentials of its own App in its root store, recorded with the box name. `cy` SHALL mint only with the App recorded for the configured box, only for installations whose numeric account id is in the configured allowlist, and only for repositories that installation covers.

#### Scenario: Another box's App
- **WHEN** the root store holds an App recorded for box `devbox` and the configured box is `mac`
- **THEN** minting is refused

#### Scenario: Non-allowlisted account or uncovered repository
- **WHEN** a grant names a repository whose owner's account id is not allowlisted, or that the installation does not cover
- **THEN** the grant is refused with a structured error naming the account or repository

### Requirement: Importing existing App credentials
`cy github import --box <box> --metadata <file> --key <file> [--user-token <file>]` SHALL validate the App metadata, the private key and the optional device-flow user token and store them in the root store as files readable only by the user, without printing any of them. The source files SHALL be left untouched.

#### Scenario: Import
- **WHEN** valid metadata, key and user token are imported
- **THEN** `cy github status` shows the App id, slug, box and user-token expiry, and no output contains the key, client secret or tokens

### Requirement: Manifest setup without a browser
`cy github setup --box <box>` SHALL serve a local page that submits the App manifest (`<owner>-<box>`, permissions, public so any account can install it) to GitHub, receive the redirect, convert the code into App credentials and store them in the root store. It SHALL print the URL and launch a browser only when stdin is a terminal and `--open` is given.

#### Scenario: Manifest conversion
- **WHEN** the local callback receives a code with the right state
- **THEN** cylinder exchanges it at `/app-manifests/<code>/conversions` and stores the App for that box

### Requirement: Device-flow user login once per box
`cy github login --box <box>` SHALL run the OAuth device flow with the App's client id, print the user code and verification URL, and store the user access token and refresh token in the root store. A second login for a box that already has a user token SHALL be refused unless `--force` is given.

#### Scenario: Login once
- **WHEN** login completes and is run again without `--force`
- **THEN** the second run is refused and the stored token is unchanged

### Requirement: App JWT with clock-skew retry
App JWTs SHALL be signed with RS256 inside the root store (`iat` 60 s in the past, `exp` 9 minutes ahead, `iss` the App's client id). When GitHub rejects a JWT for its time claims, cylinder SHALL retry once with the offset from GitHub's `Date` header.

#### Scenario: Clock ahead by 90 seconds
- **WHEN** the local clock is 90 seconds ahead of GitHub's
- **THEN** the first mint is rejected and the retry with the `Date` offset succeeds

### Requirement: Dual identity in user mode
In the default `user` mode, the token served for git and `gh` SHALL be the box App's user access token, so GitHub attributes pushes, pull requests and comments to the developer with the App's badge. The token type SHALL be recorded in audit for every mint. In `app-bot` mode the token SHALL be an installation token.

#### Scenario: Token type logged
- **WHEN** a grant's token is minted in user mode
- **THEN** the audit record of the mint says `user-to-server` and contains no token value

### Requirement: Downscoped installation tokens
In `app-bot` mode every installation token SHALL be requested with exactly the grant's repositories of that owner and the permissions its capabilities name; `workflows` SHALL be included only when the grant carries it. Each minted token SHALL be journaled (sealed with a box key) so ending the grant revokes it.

#### Scenario: Downscoped body
- **WHEN** a grant for `acme/app` with `contents=write` mints a token
- **THEN** the mint request body has `repositories: ["app"]` and `permissions: {"contents": "write"}` and no `workflows`

### Requirement: User-token refresh
When the user access token has less than 10 minutes left, cylinder SHALL refresh it with the refresh token under a box-wide lock and persist the rotated access and refresh tokens atomically before using the new access token.

#### Scenario: Rotation persisted first
- **WHEN** a refresh succeeds
- **THEN** the root store holds the new refresh token before the new access token is returned to any caller
