#!/usr/bin/env bash
# Checks what the spec `approver-appearance` says about the sources: glass comes from the system's
# components, bars and sheets keep their own background, and the minimum systems are iOS 26.0 and
# macOS 26.0 with no code for older ones. It reads text, so it finds slips, not every trick.
#
#   apps/scripts/check-appearance.sh [--self-test]
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

SOURCES=(CylinderApproverKit/Sources/ApproverUI Gallery/Sources ApproverMac ApproverIOS ApproverWidget ApproverNotificationService)
ALLOWLIST=Config/glass-allowlist.txt

# Never, also not in a file of the allowlist: "what it is|pattern".
never=(
  'the clear glass variant|Glass\.clear|(glassEffect|glass)\((in: *)?\.clear|glassEffect\(.*\.clear'
  'a custom background of a bar or sheet|\.(toolbarBackground|toolbarBackgroundVisibility|toolbarColorScheme|presentationBackground)\('
  'a custom background of a bar or sheet|(UITabBar|UINavigationBar|UIToolbar|UIBar)Appearance|barTintColor|titlebarAppearsTransparent'
  'the tab bar is hidden, as for a hand-built one|\.toolbar\( *\.hidden *, *for: *\.tabBar'
  'the tab bar is hidden|\.toolbarVisibility\([^)]*\.tabBar'
  'code for a system before 26.0|[#@](un)?available\([^)]*(iOS|macOS) *(1[0-9]|2[0-6])([^0-9]|$)'
)
# The one page whose own actions take the place of the tabs: approve and deny of an opened request.
WITHOUT_TABS=CylinderApproverKit/Sources/ApproverUI/RequestView.swift
# Only in a file of the allowlist.
listed=(
  'a custom glass effect|(^|[^A-Za-z])glassEffect'
  'a material in the content|\.(ultraThin|thin|regular|thick|ultraThick)Material|(^|[^A-Za-z])Material\.|NSVisualEffectView|UIVisualEffectView|UIGlassEffect|NSGlassEffectView'
)

# Prints the numbers of the lines of a file that match, without what is behind `//`.
lines() { sed -E 's|(^\|[^:])//.*$|\1|' "$2" | grep -nE -- "$1" | cut -d: -f1 | tr '\n' ' ' || true; }

# Checks the tree in the current folder. Returns 1 when something was found.
check() {
  local bad=0 allowed file rule hits entry dirs=() dir
  allowed=$(sed -E 's/#.*$//; s/[[:space:]]+$//' "$ALLOWLIST" | sed '/^$/d')
  while IFS= read -r entry; do
    [ -z "$entry" ] || [ -f "$entry" ] || { echo "$ALLOWLIST: $entry does not exist"; bad=1; }
  done <<<"$allowed"
  for dir in "${SOURCES[@]}"; do
    [ -d "$dir" ] || { echo "$dir does not exist"; bad=1; continue; }
    dirs+=("$dir")
  done
  while IFS= read -r file; do
    [ -n "$file" ] || continue
    for rule in "${never[@]}"; do
      [ "$file|${rule%%|*}" != "$WITHOUT_TABS|the tab bar is hidden" ] || continue
      hits=$(lines "${rule#*|}" "$file")
      [ -z "$hits" ] || { echo "$file: line $hits: ${rule%%|*}"; bad=1; }
    done
    ! grep -qxF -- "$file" <<<"$allowed" || continue
    for rule in "${listed[@]}"; do
      hits=$(lines "${rule#*|}" "$file")
      [ -z "$hits" ] || { echo "$file: line $hits: ${rule%%|*}, and the file is not in $ALLOWLIST"; bad=1; }
    done
  done < <(find "${dirs[@]}" -name '*.swift' | LC_ALL=C sort)

  # Every place that names a minimum system names 26.0, and each has one.
  expect 'IPHONEOS_DEPLOYMENT_TARGET = 26.0' Config/Base.xcconfig || bad=1
  expect 'MACOSX_DEPLOYMENT_TARGET = 26.0' Config/Base.xcconfig || bad=1
  expect 'iOS: "26.0"' project.yml || bad=1
  expect 'macOS: "26.0"' project.yml || bad=1
  expect '.iOS("26.0")' CylinderApproverKit/Package.swift || bad=1
  expect '.macOS("26.0")' CylinderApproverKit/Package.swift || bad=1
  if hits=$(grep -nE 'DEPLOYMENT_TARGET|deploymentTarget: *[^ ]' Config/*.xcconfig project*.yml |
    grep -vE '(IPHONEOS|MACOSX)_DEPLOYMENT_TARGET = 26\.0$'); then
    echo "another minimum system: $hits"
    bad=1
  fi
  return "$bad"
}

expect() { grep -qF -- "$1" "$2" || { echo "$2: does not say $1"; return 1; }; }

self_test() {
  local dir=$1 file=ApproverIOS/Planted.swift
  mkdir -p "$dir/Config" "$dir/CylinderApproverKit"
  cp Config/*.xcconfig "$ALLOWLIST" "$dir/Config/"
  cp project.yml project.push.yml "$dir/"
  cp CylinderApproverKit/Package.swift "$dir/CylinderApproverKit/"
  (cd "$dir" && mkdir -p "${SOURCES[@]}")
  cd "$dir"
  : >"$ALLOWLIST"

  # What the system brings, and words in a comment, are fine.
  cat >"$file" <<'SWIFT'
// No .glassEffect( here, and see https://example.com/glassEffect
Button("Deny") {}.buttonStyle(.glass)
GlassEffectContainer { Button("Approve") {}.buttonStyle(.glassProminent) }
Text("x").safeAreaBar(edge: .bottom) {}.background(Color.clear)
if #available(iOS 27.0, *) {}
SWIFT
  check >/dev/null || die "self-test: a clean tree fails"

  local planted
  while IFS= read -r planted; do
    printf '%s\n' "$planted" >"$file"
    if check >/dev/null; then die "self-test: did not find: $planted"; fi
  done <<'SWIFT'
Text("x").glassEffect()
Text("x").glassEffect(.regular.tint(.red), in: .capsule)
Text("x").background(.ultraThinMaterial)
Text("x").toolbarBackground(.red, for: .navigationBar)
Text("x").toolbarBackgroundVisibility(.hidden, for: .tabBar)
Text("x").presentationBackground(.thinMaterial)
let look = UITabBarAppearance()
TabView {}.toolbar(.hidden, for: .tabBar)
ScrollView {}.toolbarVisibility(.hidden, for: .tabBar)
Button("x") {}.buttonStyle(.glass(.clear))
if #available(iOS 26.0, *) {} else {}
@available(macOS 15, *) struct Old {}
SWIFT

  # The allowlist allows the effect and nothing else.
  echo "$file" >"$ALLOWLIST"
  echo 'Text("x").glassEffect(.regular)' >"$file"
  check >/dev/null || die "self-test: a listed file may use the effect"
  echo 'Text("x").glassEffect(.clear)' >"$file"
  if check >/dev/null; then die "self-test: did not find the clear variant in a listed file"; fi
  rm "$file"
  if check >/dev/null; then die "self-test: did not find a listed file that is gone"; fi
  : >"$ALLOWLIST"
  check >/dev/null || die "self-test: the empty tree fails"

  sed -i '' 's/MACOSX_DEPLOYMENT_TARGET = 26.0/MACOSX_DEPLOYMENT_TARGET = 15.0/' Config/Base.xcconfig
  if check >/dev/null; then die "self-test: did not find an older minimum system"; fi
}

cd "$APPS"
case ${1:-} in
  --self-test)
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    (self_test "$tmp")
    say "check-appearance: finds what it should"
    ;;
  '') check || die "see approver-appearance in openspec/changes/approval-apps" ;;
  *) die "unknown option '$1'" ;;
esac
