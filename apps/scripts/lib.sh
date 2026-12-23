# shellcheck shell=bash
# Shared by the scripts in this folder; source it. Works with the bash 3.2 of macOS.
# Owned by the scaffold step (README.md, "Shared files").

APPS=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck disable=SC2034 # used by the scripts that source this file
REPO=$(cd "$APPS/.." && pwd)
# shellcheck disable=SC2034
PACKAGE=$APPS/CylinderApproverKit
PROJECT=$APPS/CylinderApprover.xcodeproj
# shellcheck disable=SC2034
BUILD=$APPS/build
LOCAL_CONFIG=${APPROVER_LOCAL_CONFIG:-$APPS/Signing.local.xcconfig}

say() { printf '==> %s\n' "$*"; }

die() {
  printf '%s: %s\n' "$(basename "$0" .sh)" "$*" >&2
  exit 1
}

# Something only the owner can do. Prints it and stops: nothing is skipped silently.
owner_step() {
  printf '\nThis needs you: %s\nThen run %s again.\n' "$1" "$0" >&2
  exit 3
}

# The value of a key in the ignored signing file, else the default.
#   config APPROVER_SIGN_MODE adhoc
config() {
  local value=
  if [ -f "$LOCAL_CONFIG" ]; then
    value=$(sed -n -E "s|^[[:space:]]*$1[[:space:]]*=[[:space:]]*||p" "$LOCAL_CONFIG" | tail -1 |
      sed -E 's|[[:space:]]*//.*$||; s|[[:space:]]+$||')
  fi
  printf '%s\n' "${value:-${2:-}}"
}

# For signed builds: the local file has to be there.
require_local_config() {
  [ -f "$LOCAL_CONFIG" ] || owner_step \
    "copy apps/Config/Signing.example.xcconfig to apps/Signing.local.xcconfig and fill it in"
}

# The iPhone of APPROVER_DEVICE_ID.
require_device() {
  local device
  device=$(config APPROVER_DEVICE_ID)
  [ -n "$device" ] || owner_step \
    "set APPROVER_DEVICE_ID in apps/Signing.local.xcconfig (xcrun devicectl list devices)"
  printf '%s\n' "$device"
}

# Whether an iOS simulator runtime for this Xcode is installed. Never downloads one.
has_ios_simulator() {
  xcrun simctl list runtimes available 2>/dev/null | grep -q '^iOS '
}

# A tool from the nixpkgs this repository pins, without installing it.
nix_tool() {
  local tool=$1
  shift
  command -v nix >/dev/null || die "nix is missing; $tool comes from nixpkgs"
  nix shell --inputs-from "$REPO" "nixpkgs#$tool" -c "$tool" "$@"
}

# Builds a scheme without signing, whatever the local file says.
#   build_unsigned ApproverIOS 'generic/platform=iOS' Release [SETTING=value]…
build_unsigned() {
  local platform log settings=("${@:4}")
  platform=$(printf '%s' "$2" | tr -c 'A-Za-z0-9\n' '-')
  log=$BUILD/logs/$1-$3-$platform.log
  mkdir -p "$BUILD/logs"
  say "compile $1 for $2 ($3, unsigned)"
  xcodebuild build -quiet -project "$PROJECT" -scheme "$1" -destination "$2" -configuration "$3" \
    -derivedDataPath "$BUILD/DerivedData" \
    CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO CODE_SIGN_IDENTITY= DEVELOPMENT_TEAM= \
    ${settings[@]+"${settings[@]}"} >"$log" 2>&1 || {
    grep -E 'error:|warning:' "$log" >&2 || tail -40 "$log" >&2
    die "$1 does not compile; full log: $log"
  }
}
