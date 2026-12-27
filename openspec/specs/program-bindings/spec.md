# program-bindings Specification

## Purpose
Lets the owner give chosen secret keys to exactly one program, identified by the cdhash of its code, so that a changed build or any other program of the same user never receives them.

## Requirements

### Requirement: Signature shown before approval
`cy bind add <name> --program <path> --secret <file>/<key>… [--arg <a>…] [--stdin]` SHALL resolve the program's path and show, before asking for anything: the resolved path, the path given (when different), the nix store path containing it, the cdhash, the signing identifier, the team (or ad-hoc), whether it has the hardened runtime, whether it carries `get-task-allow`, its entitlements, the arguments and the secrets with how they are delivered.

#### Scenario: Approval screen
- **WHEN** the owner binds `./result/bin/helper`, a symlink into the nix store
- **THEN** `cy` shows the resolved store path, its store path, cdhash, identifier, hardened and `get-task-allow` flags and entitlements before the passphrase prompt

### Requirement: Programs that can never pass are refused
`cy bind add` SHALL refuse, before asking for the passphrase and without changing any file, a program whose signature is invalid, that lacks the hardened runtime, that carries `get-task-allow`, or that has the entitlement `com.apple.security.cs.allow-dyld-environment-variables`, `com.apple.security.cs.disable-library-validation` or `com.apple.security.get-task-allow`.

#### Scenario: Unhardened program
- **WHEN** the owner binds a program signed without the hardened runtime
- **THEN** `cy bind add` exits 1 saying the hardened runtime is missing, asks for no passphrase and changes no file

### Requirement: Approved by the owner passphrase
After showing the signature, `cy bind add` SHALL ask for the owner passphrase (`strong`) and write the binding - the resolved path, the cdhash, the identifier, the arguments, the sorted keys and the delivery - into the checkout's signed secrets manifest.

#### Scenario: Approved binding
- **WHEN** the owner binds a hardened program with `--secret portal/username --secret portal/password` and enters the passphrase
- **THEN** the manifest is `version = 2` with a `[[binding]]` naming the program's resolved path, its cdhash and the two keys, and its signature verifies with the owner key

### Requirement: One cdhash per binding
A binding SHALL name exactly one cdhash; binding the same name again SHALL replace it. A key SHALL be held by at most one binding, and every bound key SHALL be in a secret file the signed manifest covers. `cy bind remove <name>` SHALL drop the binding; `cy bind list` SHALL show the signed manifest's bindings.

#### Scenario: Re-binding after an update
- **WHEN** the owner runs `cy bind add login …` for a new build of the program
- **THEN** the binding `login` names only the new cdhash, and the report notes the old and new cdhash

### Requirement: Manifest compatibility
A manifest without bindings SHALL be written exactly as before (`version = 1`). A manifest with bindings SHALL be `version = 2`; `cy` SHALL refuse a version 1 manifest with bindings and a version 2 manifest without them. Every owner write SHALL keep the bindings of the previous signed manifest.

#### Scenario: Older cy
- **WHEN** a `cy` without this change reads a manifest with a binding
- **THEN** it refuses the manifest as an unsupported version rather than ignoring the binding

### Requirement: Fixed start of the bound program
`cy exec <project> <binding>` SHALL need the Keychain root, verify the default branch's signed manifest with the owner key stored in it, and find the binding. It SHALL start the program suspended with argv `[<program>, <args>…]`, an environment of exactly `PATH=/usr/bin:/bin`, `HOME` (when absolute) and `CYLINDER_SECRETS_FD` (`3` or `0`), and no open descriptor besides stdin, stdout, stderr and the secrets pipe.

#### Scenario: Clean start
- **WHEN** the caller of `cy exec` has other variables and descriptors
- **THEN** the program sees only the three variables, its fixed arguments, and descriptors 0 to 3

### Requirement: Running-code check
Before anything is written, `cy exec` SHALL check the code of the running process (not the file): valid; cdhash equal to the binding's; dynamic flags with `CS_VALID`, `CS_RUNTIME`, `CS_HARD` and `CS_KILL` and without `CS_GET_TASK_ALLOW` and `CS_DEBUGGED`; none of the refused entitlements. On any failure it SHALL kill the program, write nothing, exit 4 and print `program changed: cdhash <seen>, approved <approved>` (for a cdhash mismatch) or the failed check.

#### Scenario: Changed or different program
- **WHEN** the file at the bound path is another build or another program
- **THEN** `cy exec` kills it before it runs, writes nothing to the pipe, exits 4 and prints `program changed: cdhash <seen>, approved <approved>`

### Requirement: Delivery after the check
Only when every check passes SHALL `cy exec` write the bound keys to the pipe as one JSON object `{"<file>/<key>": "<value>"}` (at most 16 KiB), close it, resume the program and exit with its status (128 + signal when killed).

#### Scenario: Approved program
- **WHEN** `cy exec acme/app login` runs the bound, unchanged program
- **THEN** the program reads both values from fd 3, its environment holds neither value, and `cy` exits with its status

### Requirement: Audit of bound delivery
`cy exec` SHALL record `exec.bound.delivered` (binding, program, the cdhash and status flags seen, secret names, delivery, commit) before resuming the program, and `exec.bound.refused` (the cdhash seen, the approved one, the reason) when it refuses. No value SHALL appear in audit, argv, the environment, a file or any `cy` output.

#### Scenario: Audit rows
- **WHEN** one run is delivered and one is refused
- **THEN** the audit has one `exec.bound.delivered` with the cdhash and one `exec.bound.refused`, and neither holds a value

### Requirement: Bound keys refused on the grant path
The `secrets` service SHALL refuse a key held by a binding in the verified manifest, or pinned for this box in its Keychain root, naming the binding and `cy exec`. Pins SHALL be written by `cy bind add` and dropped by `cy bind remove` on a box with a Keychain root; when a pin exists, `cy exec` SHALL require the manifest binding to have the pinned cdhash and keys.

#### Scenario: Granted but bound
- **WHEN** a grant carries `secret:acme/app/portal/password#read` and `portal/password` is bound
- **THEN** `cy run` fails before starting the command, naming the binding

#### Scenario: Older manifest pushed back
- **WHEN** the default branch gets an older signed manifest without the binding or with an earlier cdhash
- **THEN** the grant path still refuses the pinned keys and `cy exec` refuses the mismatched binding on the box that pinned it
