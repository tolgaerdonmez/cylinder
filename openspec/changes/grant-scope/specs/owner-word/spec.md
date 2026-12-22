# Spec Delta

## Purpose

Says what counts as the owner's word for a `word` approval: his own answer where remote approvals are on, and the relayed quote where they are not.

## ADDED Requirements

### Requirement: Where approvals are on, a relayed quote does not approve
On a box that holds a roster, `cy approve <id> --quote` SHALL be refused with `approval.quote_off` and a hint that names the ways the owner can answer, and the grant SHALL stay `pending`. On a box without a roster a quote that contains the request's code SHALL approve a `word` grant as before.

#### Scenario: A quote on a box with a roster
- **WHEN** an orchestrator runs `cy approve <id> --quote` with the right code on a box that holds a roster
- **THEN** it is refused with `approval.quote_off` and the grant is still `pending`

#### Scenario: A quote on a box without a roster
- **WHEN** an orchestrator runs `cy approve <id> --quote` with the right code on a box without a roster
- **THEN** the grant is approved and recorded as decided by `quote`

### Requirement: The owner can give his word at the box
`cy approve <id>` without a quote SHALL approve a pending `word` grant with an owner factor: a decision signed with the owner key after the owner's presence on a machine that holds it, and the owner's passphrase at a terminal on any other box. A job SHALL NOT be able to do so.

#### Scenario: A passphrase approves a word grant
- **WHEN** the owner runs `cy approve <id>` for a pending `word` grant at a terminal of a box without the owner key and types the passphrase
- **THEN** the grant is approved and recorded as decided by `local-passphrase`

### Requirement: A word request says who decides it
Where approvals are on, the result of a pending `word` grant SHALL carry no code, and its help SHALL say that the owner decides it on a paired device or with `cy approve <id>` at the box.

#### Scenario: A pending word grant on a box with a roster
- **WHEN** a `word` grant becomes pending on a box that holds a roster
- **THEN** its result has no code and names `cy grant wait <id>` and `cy approve <id>`
