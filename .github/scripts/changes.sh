#!/usr/bin/env bash
# Compare the checked-out tree to the PR base or the previous tip of main.
set -euo pipefail

base=${1:-}
rust=false
k8s=false
apps=false
nix=false

if [[ -z "$base" ]] || ! git cat-file -e "$base^{commit}" 2>/dev/null; then
  # Manual runs and pushes without an available previous tip exercise every lane.
  rust=true k8s=true apps=true nix=true
else
  paths=$(mktemp)
  trap 'rm -f "$paths"' EXIT
  # Separate additions and deletions so a move can trigger both affected lanes.
  git diff --name-only --no-renames -z "$base" HEAD -- > "$paths"
  while IFS= read -r -d '' path; do
    case "$path" in
      .github/workflows/ci.yml | .github/workflows/apps.yml | .github/scripts/changes.sh | .github/actions/*)
        rust=true k8s=true apps=true nix=true
        ;;
      .github/scripts/kube-test-tools.sh)
        k8s=true
        ;;
      apps/*)
        apps=true
        ;;
      flake.nix | flake.lock)
        apps=true nix=true
        ;;
      nix/*)
        nix=true
        ;;
      .github/* | docs/* | openspec/* | .claude/* | AGENTS.md | CLAUDE.md | README.md | SECURITY.md | LICENSE-* | .gitignore | .gitleaks.toml | deny.toml | quality/*)
        ;;
      *)
        rust=true k8s=true
        ;;
    esac
  done < "$paths"
fi

printf 'rust=%s\nk8s=%s\napps=%s\nnix=%s\n' "$rust" "$k8s" "$apps" "$nix"
