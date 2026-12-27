# Design

## Context

See proposal.md - Why.

## Goals / Non-Goals

**Goals:**

- One atomic write and one App key check in the crate.
- An incomplete `show` answer is an error, not an empty grant.

**Non-Goals:**

- Changing what sops itself writes in place (`set`, `updatekeys`, `rotate`).
- Changing the `cy-priv` protocol.

## Approach

`secrets::owner::write_file` creates the parent directory and calls `fsutil::write_atomic` with the one mode all checkout files share. `cy-priv`'s `rotate_key` calls `key_accepted`. `Client::show` returns `ShownGrant`, whose fields are all required.

## Design Decisions

- **Mode `0644`, not `0600`.** The files are committed to the project's repository and hold no plaintext. The umask still applies, so an owner with umask `077` gets `0600` as before.
- **Unknown fields are allowed in `ShownGrant`.** The answer carries more than the shim needs, and `cy-priv` may add fields.
- **No made-up `Request`.** What a call may target depends only on capabilities and repositories, so the shim passes those (`grant::Targets`) instead of a request with invented lifetimes and mode.

## Risks / Trade-offs

- [A client newer than an old `cy-priv`] → every required field is one `show` already answers.
