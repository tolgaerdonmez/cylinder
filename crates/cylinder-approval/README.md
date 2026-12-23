# cylinder-approval

The signed objects of `cylinder-approval/1` and the checks that decide whether an approval counts.
No I/O, no clock, no state: the caller passes the time and what it holds.
The normative text is `contract.md` of the OpenSpec change `remote-approval`.

- Sign with `Signed::seal`, read with `Signed::open`. A body reaches you only as `Verified`, after its signature was checked over the exact bytes it was read from.
- `check_decision`, `check_command`, `check_decision_command`, `accept_roster`, `verify_request`, `check_sync` and `check_box_pairing` return a typed `Refusal`; `Refusal::code` is its stable name.
- `pairing`: the offer link, the claim, the six words and the box's pairing call. `hubauth`: signed API calls. `sync`: the box's sync call.
- Feature `soft`: software keys for tests and development tools.

The caller still has to refuse a nonce it has seen, remember handled command ids and the digests of decisions that were taken back, and apply a decision and mark the request as decided in one transaction.
A box that holds decisions keeps the time itself; `Decision::follows` says whether a second denial may take the place of a held one.

## Reading rules

- Decisions, commands and pairing calls with an unknown field are refused. Requests, rosters, claims and sync bodies ignore unknown fields.
- A repeated known field, a value of the wrong JSON type, a float where an integer belongs, and padded base64 are refused.
- An optional field that is `null` counts as absent (in a decision: `note`, `constraints`, `max_ttl_ms`, `scope`).
- Which of `grant`, `request`, `decision` and `hold_ms` a command has depends on its kind; one too many or too few refuses it.
- "Plain" means no control character (tab included), no U+2028 or U+2029, and no direction character (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069). Every string and every field name in a request, decision, command or roster is plain, unknown fields included, and so are a claim's `name` and `model`. The sync and box pairing bodies are not covered. Right-to-left letters are fine.
- Lengths count Unicode scalar values (Swift: `unicodeScalars.count`). "Blank" means only white space, control or zero-width characters.
- A decision may name only a scope the request lists in `subject.scopes`; no scope on a request that offers scopes means `once`. An unknown scope in a request is ignored; in a decision it is refused.
- `subject.command` has at most 32 arguments and 2000 characters in total. `validate_command` checks one before it is stored.
- Beyond single fields, a roster is refused when a name or a signing key appears twice, when a decide key is also an auth key, or when a device id does not belong to its auth key.

## Test vectors

`vectors/v1`, plain JSON:

| File | Content |
|---|---|
| `request-grant.json` | requests, one with unknown fields |
| `request-grant-job.json` | requests from a job: a named command, the scopes it offers |
| `decision-approve.json` | approvals by a device (both forms of the P-256 `s`) and by the owner key |
| `decision-approve-scope.json` | approvals of a job's request, one per scope and one without |
| `decision-deny.json` | denials by the auth key, the decide key and the owner key |
| `command-grant-end.json` | the `grant.end` command |
| `request-grant-hold.json` | a request whose box holds decisions, and the decisions about it (`object` says what a case is) |
| `command-decision-undo.json` | the `decision.undo` command; `context.decision` is what it takes back |
| `command-decision-hold.json` | the `decision.hold` command; `context.decision` is the denial it keeps longer |
| `roster.json` | rosters |
| `pairing.json` | the offer link, claim bytes, MAC, signatures, device id and the six words |
| `box-pairing.json` | the box's `open`, `poll` and `reject` calls |
| `api-auth.json` | signed API calls with their headers and signed bytes |
| `negative.json` | objects, calls and claims that must be refused, each with the reason in `refusal` |

- `keys` holds each test key: `private_b64` is the 32-byte P-256 scalar or ed25519 seed. They are derived from public text. Never use them for anything else.
- `body` is the exact signed text and `signed` the wire form. `signed_bytes_b64` is what the signature covers.
- `context` is what the object is checked against. In `negative.json` a case's own `context` replaces single values of it.
- Signatures here are deterministic. A signer with random nonces (CryptoKit) makes other signatures that are just as valid, so compare by verifying.

Regenerate after a change to the contract, and check the difference:

```sh
CYLINDER_WRITE_VECTORS=1 cargo test -p cylinder-approval --test generate
cargo test -p cylinder-approval
```

Without the variable the first test only checks that the files are current.

`src/words.txt` is the BIP-39 English word list.
