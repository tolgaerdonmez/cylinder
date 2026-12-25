# Design

## Approach

Run OpenSpec and quality independently of change detection. A Git diff from the PR base to the checked-out merge commit or from the push's previous SHA routes the product jobs. Manual runs exercise every normal job. Changes to the normal workflow or classifier exercise every lane to catch cross-cutting regressions.

| Change | Linux Rust | Kubernetes | Approver apps | NixOS evaluation |
| --- | --- | --- | --- | --- |
| Docs or OpenSpec | | | | |
| Rust, workspace config or plugin inputs | Yes | Yes | | |
| Apps | | | Yes | |
| Nix module or package | | | | Yes |
| Flake inputs | | | | Yes |
| Kubernetes tool setup | | Yes | | |
| Normal CI workflow or classifier | Yes | Yes | Yes | Yes |

The apps use pinned prebuilt XcodeGen and SwiftLint on the macOS runner. Rust runs clippy and the workspace tests on Linux. Kubernetes uses a dedicated test lane because it needs a live control plane. Release validation runs the package matrix, full macOS Cargo suite, and independent NixOS checks. Scheduled quality uses pinned prebuilt tools for its advisory, coverage and sharded mutation checks. Nix in CI is limited to package and module evaluation, sandboxed package builds and NixOS VM validation.

## Design Decisions

- Use an always-reported required check that accepts intentionally skipped jobs. This also fails when the classifier fails or a selected job is cancelled.
- Run a lightweight Nix evaluation on packaging changes. The VM and actual builds move off the PR critical path.
- Keep the regular security scan independent of file types, since secrets can be committed in any file and removed again before the final diff.

## Risks and Trade-offs

- macOS Rust and full Nix regressions surface on manual or release validation. Maintainers can dispatch those checks on a candidate branch before tagging.
- Hosted macOS runners with SIP disabled cover the same six exclusions as the current CI.
- The owner must migrate required check names when landing the redesigned workflow.
