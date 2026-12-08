# Owner runbook: the Keychain root and programs bound by cdhash

The owner runs these steps personally, in their own terminal. None of them is delegated to an agent: the Keychain password and the owner passphrase are typed only on the owner's keyboard. Never type them in a session whose screen is recorded or that an agent drives (computer use, GUI automation).

Placeholders: `<project>` = `owner/repo` (for example `acme/app`), `<checkout>` = a local clone of that project.

## 0. Prerequisite: a hardened `cy`

1. Install a `cy` that includes this change (for example from `nix build`, or by updating the cylinder input of your system configuration).
2. Check it:

   ```sh
   codesign -dvvv "$(command -v cy)" 2>&1 | grep flags     # must show flags=0x10002(adhoc,runtime)
   otool -L "$(command -v cy)"                             # only /usr/lib and /System paths
   cy keychain status                                      # "this cy: … hardened yes"
   ```

## 1. Migration: moving the key into the Keychain (once)

1. Make sure `~/.config/cylinder/cylinder.toml` has `[plugins.secrets-sops.config] owner_key = "…"` (`cy keychain migrate` copies that key into the Keychain item).
2. Note the current recipient: `cy box identity` → `recipient: age1…`.
3. At a terminal:

   ```sh
   cy keychain migrate
   ```

   If the login keychain is locked, macOS may ask for the Keychain password once; enter it. The command writes the item with an ACL that trusts only this `cy`'s cdhash, reads it back, writes the `root/keychain.json` marker and only after the copy is verified deletes `~/.local/state/cylinder/root/age.key`.
4. Verify:

   ```sh
   cy keychain status     # root: keychain, recipient: (the same as in step 2)
   cy box identity        # the same recipient
   cy doctor              # separation: keychain-bound (secrets only)
   ls ~/.local/state/cylinder/root/age.key   # must say "No such file"
   ```

   If the recipient differs, stop: the box started with a new identity and has to be added again with `cy box add`.

   If `cy keychain migrate` fails with "never migrated to it", stop: the Keychain holds an item for this box that you did not create. Do not delete it without knowing where it came from.

Note: after the migration the identity lives only in the Keychain. A program running as the same user cannot read the item, but it can **delete** it or **replace** it with its own. Either one stops the box from working; neither reveals a secret:

- If it is deleted, `cy keychain status` says "missing". Create a new identity with `cy keychain migrate` and add the box again with its new recipient (`cy box remove`, then `cy box add`).
- If it is replaced, `cy` cannot tell. The only signs: secrets no longer decrypt and `cy box identity` shows a different recipient. **Never** register a recipient change you cannot explain with `cy box add`: that recipient belongs to whoever replaced the item, and new secrets encrypted to it go to them. Treat the box as compromised.

## 2. Binding a program

1. Build the program signed with the hardened runtime (in its nix derivation or by hand):

   ```sh
   codesign -f -s - -o runtime ./result/bin/portal-login-helper
   ```

2. In `<checkout>`:

   ```sh
   cy bind add portal-login --program ./result/bin/portal-login-helper \
     --secret portal-login/username --secret portal-login/password --secret portal-login/totp-seed
   ```

   `cy` shows the real path, the nix store path, the **cdhash**, identifier, team, hardened (must be yes), get-task-allow (must be no), entitlements, arguments and secrets. If they match the build you expect, enter the owner passphrase. `cy` refuses an unhardened or debuggable program before asking for the passphrase.
3. Publish: `git commit` and `git push` (`.cylinder/secrets.manifest` and `.sig`). `cy exec` reads the default branch.
4. Try it: `cy exec <project> portal-login`. These secrets are no longer served through `cy run` or the grant path.

## 3a. Rehearsing the Keychain prompt (once, recommended)

This tries the `cy keychain trust` prompt on a throwaway keychain without touching the real item. The prompt takes the throwaway keychain's password `rehearsal`, not your login password. Run these in order in one terminal:

```sh
CY="$(command -v cy)"     # the hardened cy from section 0
P="$(mktemp -d)"
export CYLINDER_STATE_DIR="$P/state" CYLINDER_CONFIG_DIR="$P/config"
mkdir -p "$CYLINDER_CONFIG_DIR"
printf '[plugins.secrets-sops.config]\nowner_key = "5866666666666666666666666666666666666666666666666666666666666666"\n' \
  > "$CYLINDER_CONFIG_DIR/cylinder.toml"
security create-keychain -p rehearsal "$P/rehearsal.keychain-db"
"$CY" keychain migrate --keychain "$P/rehearsal.keychain-db"
# An "updated cy": the same code, another cdhash.
cp "$CY" "$P/cy-new" && codesign -f -s - -o runtime -i cy-new "$P/cy-new"
codesign -dvvv "$P/cy-new" 2>&1 | grep CDHash=     # note this value
"$P/cy-new" keychain status                         # root: untrusted, no prompt
"$P/cy-new" keychain trust                          # the PROMPT appears here
```

The dialog says `cy-new` wants to use your confidential information in the "cylinder" item and asks for the keychain password. If the program name is not `cy-new`, press Deny. Otherwise type `rehearsal` and press **Allow** (not Always Allow). `trust` exits 0.

Proof that it worked (all three):

```sh
"$P/cy-new" keychain status   # root: keychain, this cy: cdhash <the CDHash you noted>; no prompt
"$CY" keychain status         # root: untrusted: the old cdhash can no longer read; no prompt
security dump-keychain -a "$P/rehearsal.keychain-db" | grep -o 'cdhash H"[0-9a-f]*"'
                              # one line, the CDHash you noted
```

If you press Deny, `trust` exits 1 and nothing changes. If a second dialog appears after Allow, or the last command prints more than one line, stop.

Clean up:

```sh
security delete-keychain "$P/rehearsal.keychain-db"
rm -rf "$P"; unset CYLINDER_STATE_DIR CYLINDER_CONFIG_DIR
security list-keychains -d user   # rehearsal.keychain-db must not be listed
```

## 3b. After a `cy` update (the real item; once per update)

A new `cy` has a different cdhash and cannot read the Keychain item. Until this step `cy exec` and secret reads fail with "may not read the Keychain root … run `cy keychain trust`" (LaunchAgent jobs fail too). No dialog appears on its own.

1. `cy keychain status` → `root: untrusted` and the new `cy`'s cdhash. Note it.
2. At a terminal:

   ```sh
   cy keychain trust
   ```

3. The dialog is the one from 3a, but the program is `cy` and the item is in the login keychain. Check the program name, enter your **login keychain password** and press **Allow**. Never enter a password into such a dialog when you did not expect it or when it names another program.
4. Proof that it worked:

   ```sh
   cy keychain status            # root: keychain, this cy: cdhash <from step 1>; no prompt
   cy exec <project> <binding>   # works as usual, no prompt
   ```

   Optionally try the old build too: `/nix/store/<old>-cylinder-…/bin/cy keychain status` → `root: untrusted`. `cy` deletes and re-creates the item, so only the new cdhash is left in the ACL.

## 4. After a bound program is updated

A new build has a new cdhash. `cy exec` kills the program before it runs:

```text
error: program changed: cdhash <new>, approved <old>; nothing was delivered …
```

1. Check that the new build comes from the source you expect (nix store path, git revision).
2. Run the `cy bind add` command from section 2 again **with the same name** (it replaces the old cdhash) and enter the passphrase.
3. `git commit` and `git push`, then try `cy exec`.

## Rolling back

- To remove a binding: `cy bind remove <name>`, then commit and push; the keys are readable through the grant path again.
- Giving up the Keychain root does not bring back `age.key` once it is deleted: the box needs a new identity. Do not skip the verification in section 1.
