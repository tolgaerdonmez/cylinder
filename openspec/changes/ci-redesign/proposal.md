# Proposal

## Why

Routine PRs wait for Nix package builds, a NixOS VM and overlapping macOS test runs. A documentation edit pays the same cost as a change to the executable.

## What Changes

- Classify changed files once and run the applicable Linux, NixOS evaluation and approver app jobs in parallel.
- Keep secret scanning, quality checks and OpenSpec validation on every PR and push to main.
- Move the Nix package builds, VM test and full macOS Rust suite into a tag and manually triggered release validation workflow.

## Capabilities

Repository automation only. This change uses `skip_specs: true`.

## Impact

GitHub Actions and the required check names on main. The repository owner coordinates branch protection with the workflow rollout.
