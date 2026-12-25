#!/usr/bin/env bash
# Build the native release binaries and stage the uncompressed CLI and plugin trees.
set -euo pipefail

target=${1:?usage: build-rust.sh <target> <staging-directory>}
stage=${2:?missing staging directory}
case "$target" in
  aarch64-apple-darwin) os=macos; arch=arm64; machine=arm64 ;;
  x86_64-apple-darwin) os=macos; arch=x86_64; machine=x86_64 ;;
  aarch64-unknown-linux-gnu) os=linux; arch=arm64; machine=aarch64 ;;
  x86_64-unknown-linux-gnu) os=linux; arch=x86_64; machine=x86_64 ;;
  *) echo "Unsupported release target: $target" >&2; exit 2 ;;
esac
test "$(uname -m)" = "$machine"
case "$os" in
  macos) test "$(uname -s)" = Darwin ;;
  linux) test "$(getconf GNU_LIBC_VERSION)" = 'glibc 2.35' ;;
esac

mkdir "$stage"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$stage/build}"
version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "cylinder") | .version')
axi_version=$(cargo metadata --locked --no-deps --format-version 1 | jq -er '.packages[] | select(.name == "cylinder-axi") | .version')
cargo build --locked --release --target "$target" --bins -p cylinder -p cylinder-hub -p cylinder-axi
bin="$CARGO_TARGET_DIR/$target/release"
mkdir "$stage/packages"
cli="$stage/packages/cylinder-cli-$version-$target"
axi="$stage/packages/axi-$axi_version-$os-$arch"
mkdir "$cli"
install -m 0755 "$bin/cy" "$bin/cy-priv" "$bin/cy-hub" "$cli/"
cp LICENSE-APACHE LICENSE-MIT docs/distribution.md "$cli/"
"$bin/cy-axi" bundle "$axi"

for executable in "$cli"/cy{,-priv,-hub} "$axi/cy-axi"; do
  if [[ "$os" == macos ]]; then
    test "$(lipo -archs "$executable")" = "$arch"
  else
    case "$arch" in
      arm64) elf='ARM aarch64' ;;
      x86_64) elf=x86-64 ;;
    esac
    file "$executable" | grep -Eq "ELF 64-bit.*$elf"
  fi
done
"$cli/cy" --version | grep -Fx "cy $version"
"$cli/cy-hub" --help | grep -q serve
python3 scripts/release/smoke-rust.py "$cli" "$axi"
