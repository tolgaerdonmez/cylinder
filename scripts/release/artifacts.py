#!/usr/bin/env python3
"""Check release versions and asset names; render Homebrew files from SHA-256 values."""

import argparse
import hashlib
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[2]
REPO = "tolgaerdonmez/cylinder"
TARGETS = {
    ("macos", "arm64"): "aarch64-apple-darwin",
    ("macos", "x86_64"): "x86_64-apple-darwin",
    ("linux", "arm64"): "aarch64-unknown-linux-gnu",
    ("linux", "x86_64"): "x86_64-unknown-linux-gnu",
}


def package_version(manifest):
    with (ROOT / manifest).open("rb") as source:
        return tomllib.load(source)["package"]["version"]


def check_version(version):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version):
        raise SystemExit("Expected an X.Y.Z release version")
    settings = (ROOT / "apps/Config/Base.xcconfig").read_text()
    app = re.findall(r"^MARKETING_VERSION = (\S+)$", settings, re.M)
    if version != package_version("Cargo.toml") or app != [version]:
        raise SystemExit("The tag, CLI version and app marketing version must agree")


def cli_name(version, target):
    return f"cylinder-cli-{version}-{target}.tar.gz"


def expected_assets(version):
    axi = package_version("plugins/axi/Cargo.toml")
    names = {cli_name(version, target) for target in TARGETS.values()}
    names.update(f"axi-{axi}-{os}-{arch}.tar.gz" for os, arch in TARGETS)
    names.update({
        f"Cylinder-{version}-macos-universal.dmg",
        f"cylinder-sdk-{version}.tar.gz",
        f"cylinder-notarization-{version}.json",
    })
    return names


def manifest(directory, version):
    names = expected_assets(version)
    actual = {asset.name for asset in directory.iterdir()}
    if actual != names:
        raise SystemExit(f"Missing assets: {names - actual}; unexpected assets: {actual - names}")
    with (directory / "SHA256SUMS").open("x") as output:
        for name in sorted(names):
            with (directory / name).open("rb") as source:
                checksum = hashlib.file_digest(source, "sha256").hexdigest()
            output.write(f"{checksum}  {name}\n")


def write_file(tap, relative, content):
    path = tap / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content)


def cask(tap, version, extension, checksum):
    write_file(tap, "Casks/cylinder.rb", f'''cask "cylinder" do
  version "{version}"
  sha256 "{checksum}"

  url "https://github.com/{REPO}/releases/download/v#{{version}}/Cylinder-#{{version}}-macos-universal.{extension}"
  name "Cylinder"
  desc "Review agent access requests from the menu bar"
  homepage "https://github.com/{REPO}"

  depends_on macos: :tahoe

  app "Cylinder.app"
end
''')


def formula(tap, version, checksums):
    header = f'''class CylinderCli < Formula
  desc "Scoped keys, secrets and permissions for AI agents"
  homepage "https://github.com/{REPO}"
  license any_of: ["Apache-2.0", "MIT"]

  depends_on "git"
  depends_on "sops"
'''
    base = f"https://github.com/{REPO}/releases/download/v{version}"
    sources = ""
    for os in ("macos", "linux"):
        sources += f"\n  on_{os} do\n"
        for arch, block in (("arm64", "arm"), ("x86_64", "intel")):
            name = cli_name(version, TARGETS[os, arch])
            sources += (
                f"    on_{block} do\n"
                f'      url "{base}/{name}"\n'
                f'      sha256 "{checksums[name]}"\n'
                "    end\n"
            )
        sources += "  end\n"
    body = '''
  def install
    bin.install "cy", "cy-priv", "cy-hub"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/cy --version")
    assert_match "serve", shell_output("#{bin}/cy-hub --help")
  end
end
'''
    write_file(tap, "Formula/cylinder-cli.rb", header + sources + body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    modes = parser.add_subparsers(dest="mode")
    assets = modes.add_parser("manifest")
    assets.add_argument("directory", type=Path)
    tap = modes.add_parser("tap")
    tap.add_argument("directory", type=Path)
    tap.add_argument("checksums", type=Path)
    bootstrap = modes.add_parser("bootstrap-cask")
    bootstrap.add_argument("directory", type=Path)
    bootstrap.add_argument("checksum")
    args = parser.parse_args()
    if args.mode == "bootstrap-cask":
        if args.version != "0.1.0" or not re.fullmatch(r"[0-9a-f]{64}", args.checksum):
            parser.error("Expected the original 0.1.0 release and its SHA-256")
        cask(args.directory, args.version, "zip", args.checksum)
        return
    check_version(args.version)
    if args.mode == "manifest":
        manifest(args.directory, args.version)
    if args.mode == "tap":
        checksums = {}
        for line in args.checksums.read_text().splitlines():
            checksum, name = line.split()
            if not re.fullmatch(r"[0-9a-f]{64}", checksum) or name in checksums:
                parser.error("Invalid or duplicate checksum entry")
            checksums[name] = checksum
        if checksums.keys() != expected_assets(args.version):
            parser.error("The manifest must cover exactly the release asset set")
        dmg = f"Cylinder-{args.version}-macos-universal.dmg"
        cask(args.directory, args.version, "dmg", checksums[dmg])
        formula(args.directory, args.version, checksums)


if __name__ == "__main__":
    main()
