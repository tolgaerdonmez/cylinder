#!/usr/bin/env bash
# Shows the screens of ApproverUI with made-up content (apps/Gallery), or saves pictures of them.
#
#   apps/scripts/gallery.sh mac <out.png> [-dark YES] [-scale 1.4] [-room 420] [-do "<steps>"] <what>
#   apps/scripts/gallery.sh phone <out.png> [-dark YES] [-text <size>] [-end YES] [-done approve|deny [-then undo|end|note]] <what>
#   apps/scripts/gallery.sh film <folder> [-dark YES] [-still YES]
#   apps/scripts/gallery.sh build mac|phone
#
# <what> is `-screen <name>` (an unknown name lists them), or `-scene <scene of the fake hub>
# [-index <n>]` for a real session on it. The phone is the booted simulator, or the one named in
# APPROVER_SIMULATOR; it has to be booted. <size> is a name of `simctl ui content_size`. `-box away|faster|refused|slow`
# plays a box that has not checked in, was faster than "Undo", does not take it, or lets one wait.
#
# `film` photographs the Mac's panel outside of every screen, about a hundred times a second while it goes from page to
# page: a folder for each change, with `frames.tsv` (time, upper and lower edge). The upper edge has to be the same in
# every line.
set -euo pipefail
# shellcheck source=lib.sh
. "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

GALLERY=$APPS/Gallery
ID=dev.cylinder.local.gallery
SIMULATOR=${APPROVER_SIMULATOR:-booted}

build() {
  case $1 in
    mac) swift build --package-path "$GALLERY" --quiet ;;
    phone)
      local sdk app built
      sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
      swift build --package-path "$GALLERY" --scratch-path "$GALLERY/.build/phone" --quiet \
        --triple arm64-apple-ios26.0-simulator --sdk "$sdk"
      built=$(swift build --package-path "$GALLERY" --scratch-path "$GALLERY/.build/phone" \
        --triple arm64-apple-ios26.0-simulator --sdk "$sdk" --show-bin-path)
      app=$GALLERY/.build/Gallery.app
      rm -rf "$app"
      mkdir -p "$app"
      cp "$built/Gallery" "$app/"
      cp -R "$built"/*.bundle "$app/"
      cp "$GALLERY/Info.plist" "$app/"
      codesign --force --sign - "$app" 2>/dev/null
      xcrun simctl install "$SIMULATOR" "$app"
      ;;
    *) die "build mac or phone" ;;
  esac
}

case ${1:-} in
  build) build "${2:-}" ;;
  mac)
    out=${2:?a file for the picture}
    shift 2
    "$(swift build --package-path "$GALLERY" --show-bin-path)/Gallery" -out "$out" "$@"
    ;;
  film)
    out=${2:?a folder for the pictures}
    shift 2
    "$(swift build --package-path "$GALLERY" --show-bin-path)/Gallery" -film "$out" "$@"
    ;;
  phone)
    out=${2:?a file for the picture}
    shift 2
    look=light
    size=large
    arguments=()
    while [ $# -gt 0 ]; do
      case $1 in
        -dark) look=dark ;;
        -text) size=$2 ;;
        *) arguments+=("$1" "$2") ;;
      esac
      shift 2
    done
    xcrun simctl ui "$SIMULATOR" appearance "$look"
    xcrun simctl ui "$SIMULATOR" content_size "$size"
    xcrun simctl terminate "$SIMULATOR" "$ID" 2>/dev/null || true
    xcrun simctl launch "$SIMULATOR" "$ID" "${arguments[@]}" >/dev/null
    sleep "${WAIT:-3}"
    xcrun simctl io "$SIMULATOR" screenshot --type=png "$out" 2>/dev/null
    ;;
  *) die "mac, film, phone or build" ;;
esac
