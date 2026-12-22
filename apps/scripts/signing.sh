# shellcheck shell=bash
# Shared by mac-build.sh, mac-install.sh and ios-install.sh; source it after lib.sh. What each
# mode is for: apps/docs/signing.md.

DRY_RUN=${DRY_RUN:-}

# Runs a command, or only prints it in a dry run.
run() {
  if [ -n "$DRY_RUN" ]; then
    printf '    would run: %s\n' "$(printf '%q ' "$@")"
  else
    "$@"
  fi
}

# In a dry run: a step that only the owner can do and that may come up.
may_need_you() {
  [ -z "$DRY_RUN" ] || printf '    may need you: %s\n' "$1"
}

known_mode() {
  case $1 in
    adhoc | personal | team | release) ;;
    *) die "unknown mode '$1': adhoc, personal, team or release" ;;
  esac
}

# The local file with a team and a prefix in it.
require_team() {
  require_local_config
  [[ $(config APPROVER_TEAM_ID) =~ ^[A-Z0-9]{10}$ ]] || owner_step \
    "set APPROVER_TEAM_ID in apps/Signing.local.xcconfig (ten characters, from the membership page)"
  case $(config APPROVER_BUNDLE_PREFIX) in
    '' | com.example | dev.cylinder.local) owner_step \
      "set APPROVER_BUNDLE_PREFIX in apps/Signing.local.xcconfig to a reverse domain of whoever signs" ;;
  esac
}

# Whether the login keychain has a valid certificate of this kind for the team. Only lists names.
has_certificate() {
  security find-identity -v -p codesigning | grep -F "\"$1: " | grep -qF "($(config APPROVER_TEAM_ID))"
}

# What the owner has to do about a failed command, from its output. Nothing when it is not that.
# Each line: the step, then what the tools say, with ~ between alternatives.
owner_step_in() {
  local log=$1 pattern step
  while IFS='|' read -r step pattern; do
    if grep -qiE -- "$(printf '%s' "$pattern" | tr '~' '|')" "$log"; then
      printf '%s\n' "$step"
      return
    fi
  done <<'STEPS'
unlock the iPhone and keep it unlocked|could not be, unlocked~device is locked~device was locked~reason: locked~passcode protected~unlock .* to continue
trust the developer on the iPhone: Settings > General > VPN & Device Management|explicitly trusted by the user
turn on Developer Mode on the iPhone: Settings > Privacy & Security > Developer Mode|developer mode
connect the iPhone by cable, unlock it and tap Trust|must be paired~not paired~not connected~unable to locate a device~no device found
sign in to Xcode with the Apple account: Xcode > Settings > Accounts|no accounts?[: ]~no account for team~unable to log in~session has expired
accept the new developer agreement at developer.apple.com (the Account Holder)|license agreement
register the device in the team at developer.apple.com, or run the app once from Xcode with the device selected|no devices~isn.t registered~not include the .*device~provisioning profile for this executable was not found
create the certificate named above: Xcode > Settings > Accounts > Manage Certificates|no signing certificate~no certificate for team
allow the profile named above: the App ID and its capabilities must exist in the team|no profiles for~requires a provisioning profile~doesn.t (include|support) the
allow the use of the signing key when the login keychain asks|errsecinteractionnotallowed~user interaction is not allowed
STEPS
}

# Runs a command with its output in a log. When it fails, stops with the owner's step if there is
# one, else with the errors.
#   logged <name> command…
logged() {
  local name=$1 log=$BUILD/logs/$1.log step
  shift
  if [ -n "$DRY_RUN" ]; then
    run "$@"
    return
  fi
  mkdir -p "$BUILD/logs"
  if "$@" >"$log" 2>&1; then return; fi
  { grep -iE 'error:' "$log" || tail -20 "$log"; } | sort -u | head -20 >&2
  step=$(owner_step_in "$log")
  [ -z "$step" ] || owner_step "$step"
  die "$name failed; full log: $log"
}

# Builds a scheme in the release configuration, signed as the mode says. The mode is passed on, so
# it wins over the one in the local file.
#   build_signed <scheme> <mode> <destination>
build_signed() {
  local scheme=$1 mode=$2 destination=$3 provisioning=()
  # Lets Xcode fetch or make development profiles in the team.
  [ "$mode" = adhoc ] || provisioning=(-allowProvisioningUpdates)
  say "build $scheme ($mode)"
  logged "$scheme-$mode" xcodebuild build -quiet -project "$PROJECT" -scheme "$scheme" \
    -destination "$destination" -configuration Release -derivedDataPath "$BUILD/DerivedData-signed" \
    ${provisioning[@]+"${provisioning[@]}"} APPROVER_SIGN_MODE="$mode"
}

# release mode: archives with development signing, then lets Xcode sign the copy for distribution,
# which also finds the distribution profile.
#   build_exported <scheme> <export method> <destination>
build_exported() {
  local scheme=$1 method=$2 destination=$3 work=${BUILD:?}/release
  say "archive $scheme (development signing)"
  run rm -rf "${BUILD:?}/release"
  logged "$scheme-archive" xcodebuild archive -quiet -project "$PROJECT" -scheme "$scheme" \
    -destination "$destination" -configuration Release -derivedDataPath "$BUILD/DerivedData-signed" \
    -archivePath "$work/$scheme.xcarchive" -allowProvisioningUpdates APPROVER_SIGN_MODE=team
  say "sign it for distribution ($method)"
  if [ -z "$DRY_RUN" ]; then
    # In the ignored build folder: it names the team.
    cat >"$work/ExportOptions.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>method</key>
	<string>$method</string>
	<key>signingStyle</key>
	<string>automatic</string>
	<key>teamID</key>
	<string>$(config APPROVER_TEAM_ID)</string>
</dict>
</plist>
PLIST
  fi
  logged "$scheme-export" xcodebuild -exportArchive -archivePath "$work/$scheme.xcarchive" \
    -exportPath "$work" -exportOptionsPlist "$work/ExportOptions.plist" -allowProvisioningUpdates
}
