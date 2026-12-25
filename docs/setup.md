# Set up Cylinder

On a fresh Mac the agent does the work. Besides confirming its proposed config, you are needed twice, both in the browser, for things an agent must not do for you. There is no passphrase: later, a `strong` approval asks for your Touch ID.

| Step | Agent | You |
|---|---|---|
| 1. Install | installs `cy` | |
| 2. Configure | proposes a box name, your commit identity (from `git config`) and your GitHub accounts, then writes `cylinder.toml` | confirm |
| 3. GitHub App | runs `cy github setup` and gives you a local link | create the App, install it on your repositories, turn on the device flow |
| 4. Log in | runs `cy github login` and gives you a code | enter the code on github.com |
| 5. Keys (macOS) | runs `cy keychain init` and adds the owner key it prints to the config | |
| 6. Check | runs `cy doctor` | |

The steps in detail:

**1. Install.** *Agent.* Follow the [installation guide](distribution.md).

**2. Configure the box.** *Agent*, after *you* confirm its proposal: a name for this machine, the name and email agent commits should show, and the GitHub accounts `cy` may mint tokens for.
It writes `~/.config/cylinder/cylinder.toml`, with each account's numeric id from the `id` field of `https://api.github.com/users/<login>`:

```toml
box = "laptop"

[identity]                                # who agent commits show as
name = "Ada Lovelace"
email = "ada@example.com"

[plugins.github-app.config]
owner = "ada"                             # the App will be named ada-laptop
accounts = { ada = 1234567, acme = 7654321 }   # accounts cy may mint for: login = numeric id
```

**3. Create the box's GitHub App.** *Agent* runs:

```sh
cy github setup --box laptop
```

*You:* open the local link it prints and create the App on the page GitHub shows, install it on the repositories agents may use, and turn on "Enable Device Flow" in the App's settings.

**4. Log in.** *Agent* runs:

```sh
cy github login --box laptop
```

*You:* open the address it prints and enter the code. This happens once per box.

**5. Create the box's keys in the Keychain (macOS).** *Agent* runs:

```sh
cy keychain init
```

It creates the box's age identity and the owner key that signs agent secrets inside a Keychain item that only this `cy` can read. Neither key is ever written to a file, and no passphrase is set.
It prints the owner key's public half as `owner_key = "…"`; the agent adds that line under `[plugins.secrets-sops.config]` in `cylinder.toml`.

From then on, the owner actions on this Mac (approving a `strong` grant, accepting a project policy, signing agent secrets) show a macOS prompt that you confirm with Touch ID or your account password.
The prompt names what it approves: read it before you confirm. No prompt can appear without a logged-in GUI session (over SSH, say), so those actions wait until you are at the Mac.
After each `cy` update, *you* run `cy keychain trust` once and approve the Keychain prompt.

> [!NOTE]
> On Linux and remote boxes owner actions use a passphrase instead: *you* run `cy passphrase set` and `cy secret owner-key init` at a terminal ([guide](guide.md#the-keychain-on-macos)).
> A Mac set up with passphrases before keeps working as it is; `cy keychain migrate --owner-key` moves it to the Keychain, and `cy doctor` says so.

**6. Check the box.** *Agent* runs:

```sh
cy doctor
```

It checks the journal, the audit chain, the App, the plugins, where the box's keys live and how owner actions are confirmed.

From here your orchestrator (the agent or script that hands out work) requests grants and runs agents in them.

**7. Grant a job and run an agent in it.** The default profile asks for contents, pull-request and issue write access, which your orchestrator gets at once for one repository:

```console
$ cy grant fix-123 --repo acme/app --harness claude
grant g_b685b53ee1188b39: active
grant for `fix-123` on box `laptop` (user mode): github:acme/app#contents=write, github:acme/app#pull-requests=write, github:acme/app#issues=write, github:acme/app#metadata=read
workspace: …/g_b685b53ee1188b39  (source …/g_b685b53ee1188b39/env)
expires: 2026-12-12T18:23:18Z

$ cy run --grant g_b685b53ee1188b39 --end-on-exit -- claude
```

Inside, `git push` and `gh pr create` work for `acme/app` and nothing else, each commit ends with `Agent: fix-123 (claude, laptop)`, and the grant ends when the agent exits.

**8. Approve a wider grant.** Two repositories are `word`: the request must say what it is for and why, and your orchestrator decides it in its own name, with a reason.

```console
$ cy grant wide-1 --repo acme/app --repo acme/lib \
    --what "Rename the parser option in both repositories" \
    --why "The app breaks unless the library changes with it"
grant g_04993b53f14b0e6a: pending
…; escalated: writes to 2 repositories
needs an orchestrator, which decides in its own name: `cy approve g_04993b53f14b0e6a --reason "<why>"` or `cy deny g_04993b53f14b0e6a --reason "<why>"`; the owner may decide it too. Then `cy grant resume g_04993b53f14b0e6a`
to wait for the answer: cy grant wait g_04993b53f14b0e6a
requester says: "Rename the parser option in both repositories" - why: "The app breaks unless the library changes with it"

$ cy approve g_04993b53f14b0e6a --reason "the rename has to land in both"
$ cy grant resume g_04993b53f14b0e6a
grant g_04993b53f14b0e6a: active
```

A `strong` grant (anything no rule matches) waits for you instead: `cy approve g_…` shows the Touch ID prompt on the Mac.

Next: [secrets for agents](guide.md#agent-secrets), [policy rules](guide.md#grants), [Linux boxes](guide.md#linux-boxes-and-remote-boxes) and the [`cy axi` agent interface](guide.md#agent-interface-cy-axi).
