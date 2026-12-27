# signed-secret-manifest Specification

## Purpose
Makes cylinder trust a secret file only when the owner signed its exact ciphertext and the file is on the project's resolved default branch, because sops and age prove confidentiality but not who wrote a file.

## Requirements

### Requirement: The owner signs a manifest
The manifest `.cylinder/secrets.manifest` SHALL name the project and map every trusted secret file to the SHA-256 of its ciphertext; `.cylinder/secrets.manifest.sig` SHALL hold an ed25519 signature over a domain-separated encoding of the manifest bytes. Owner writes SHALL re-sign it, carrying over only entries whose current ciphertext still matches the previously signed manifest and adding the files the command itself wrote.

#### Scenario: Unsigned file in the checkout is not adopted
- **WHEN** a file encrypted to the box's recipient is added to the owner's checkout by someone else and the owner then runs `cy secret set agent bedesten`
- **THEN** the new manifest covers `agent` but not the added file, and the command warns that the added file is not signed

### Requirement: Reads verify against the pinned owner key
Reading secrets SHALL verify the manifest signature against the `owner_key` in the box's owner config, never a key from the repository, and SHALL refuse when no owner key is configured, the signature is invalid, or the manifest names another project.

#### Scenario: Tampered manifest
- **WHEN** a worker edits a hash in the manifest on the default branch
- **THEN** every read for that project fails naming the invalid signature

#### Scenario: Manifest signed by another key
- **WHEN** the manifest and signature on the default branch were made with a key other than the pinned owner key
- **THEN** every read for that project fails

### Requirement: Only covered files from the resolved commit are read
The manifest, its signature and every secret file SHALL be read from the default-branch commit the `project-source` service resolves, never from a worktree. A file SHALL be read only when the manifest covers it and its ciphertext's SHA-256 matches. The `project-source` service SHALL offer reading one file under `.cylinder/` at a resolved commit; a source that cannot SHALL make secret reads fail.

#### Scenario: Planted file refused
- **WHEN** a worker merges a new file encrypted to the box's recipient into the default branch without the owner signing it, and a job is granted a key in it
- **THEN** the read fails saying the file is not covered by the owner-signed manifest

#### Scenario: Replaced ciphertext refused
- **WHEN** a worker replaces a covered file's ciphertext on the default branch with a new encryption to the box's recipient
- **THEN** the read of that file fails with a hash mismatch

#### Scenario: Worker branch ignored
- **WHEN** a worker's pushed branch holds a different, validly encrypted value for a granted key
- **THEN** the job reads the default branch's value
