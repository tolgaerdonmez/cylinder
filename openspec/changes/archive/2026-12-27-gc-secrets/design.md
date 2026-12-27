# Design

## Context

See proposal.md - Why.
`cy run` takes the grant's run lock (`<run_dir>/<grant>/lock`, `flock`) before it creates `<workspace>/secrets` (`delivery::Dir`), and removes the directory when the command exits. The kernel drops the lock with a killed wrapper; the directory stays. The lifecycle backstop (`grant::maintain`, before every non-hot command) already ends `--end-on-exit` grants whose lock is free, which removes their workspace; grants without `--end-on-exit` keep theirs.

## Goals / Non-Goals

**Goals:**

- The owner has one command that removes every secrets directory no live run needs, and doctor tells them when to run it.
- A live run never loses its files to the cleanup.

**Non-Goals:**

- Keeping the files off disk on macOS (RAM disk, fd passing, zero-overwrite): the owner kept them on the normal file system.
- Automatic cleanup at every `cy` start (see Design Decisions).
- Protecting files between the kill and the next `cy gc`; they stay `0400` in a `0700` directory as before.

## Approach

```
cy gc                                       cy doctor
  maintain (as before)                        maintain (as before)
  for <root>/<grant>/secrets (a real dir):    for <root>/<grant>/secrets (a real dir):
    probe <run_dir>/<grant>/lock read-only      probe the lock the same way
      held      -> live run, skip               free or missing -> leftover_secrets
      free      -> keep it locked, remove dir   warning: run `cy gc`
      missing   -> remove dir
      error     -> secrets.failed (not clean)
```

- **`delivery::leftovers`** lists, **`delivery::sweep`** removes. Both scan the workspace root and probe each grant's run lock with `fsutil::try_lock_existing` (read only, never created), as the backstop does.
- **`cy gc`** (`cli::gc`, also behind `cy-priv`'s `gc` op) runs `sweep` after the maintenance; **`cy doctor`** runs `leftovers` in its report.

## Design Decisions

- **The run lock is the liveness signal.** It is what `cy run` already holds for the whole run and what the backstop already trusts; a pid file or the grant state would add a second source of truth. Holding the lock while removing means a `cy run` starting at that moment gets `run.busy` instead of a half-removed directory.
- **In `cy gc`, not in the backstop.** The backstop runs before every non-hot command, including `cy doctor`, which would then never see a leftover to report; the owner asked for an explicit `cy gc` plus a doctor hint. `cy run` already wipes its own grant's stale directory before delivering.
- **A missing lock counts as no run.** `cy run` creates the lock before the directory, so a directory without a lock has no run.
- **Links are not followed.** Only a `secrets` entry that is itself a directory (`symlink_metadata`) is a candidate, so a job cannot point gc at another directory.
- **A warning, not unhealthy.** Leftovers are a cleanup to do, not a broken state; doctor's other advisories (gh login, clock skew) are warnings too.

## Risks / Trade-offs

- [Files stay on disk between a kill and the next `cy gc`] → accepted by the owner; doctor points at them and the README task documents the limit.
- [A lock that cannot be probed] → the directory stays and gc reports it in `secrets.failed`; doctor leaves it out rather than guess.
