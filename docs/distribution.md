# Install Cylinder

## macOS app

```sh
brew tap tolgaerdonmez/cylinder
brew trust --cask tolgaerdonmez/cylinder/cylinder
brew install --cask tolgaerdonmez/cylinder/cylinder
```

You can also download the signed macOS archive from [GitHub Releases](https://github.com/tolgaerdonmez/cylinder/releases).
Open the ZIP or DMG, move Cylinder to Applications, then launch it from there. The app requires macOS 26 or later.
See [pairing and remote approvals](guide.md#remote-approvals) to connect it to your hub.

The iPhone app is coming soon to the App Store.

## CLI and hub

The Homebrew formula becomes available with the first complete desktop release. It installs `cy`, `cy-hub`, and the `cy-priv` helper together.

```sh
brew tap tolgaerdonmez/cylinder
brew trust --formula tolgaerdonmez/cylinder/cylinder-cli
brew install tolgaerdonmez/cylinder/cylinder-cli
```

The complete release also includes `cylinder-cli-<version>-<target>.tar.gz` for macOS and GNU Linux on ARM64 and x86-64.
On Linux, use glibc 2.35 or later. Verify the archive, extract it, and install the three executables together in a directory on your PATH.
Keep the helper at mode 0755. Use the [NixOS module](guide.md#linux-boxes-and-remote-boxes) for a separated Linux box.

Until the prebuilt CLI is available, use `nix profile install github:tolgaerdonmez/cylinder` for the CLI, hub, and helper.
From a checkout, use `cargo install --locked --path .` for the CLI and helper and `cargo install --locked --path crates/cylinder-hub` for the hub.
On macOS, use the Nix build or run `scripts/sign-macos.sh "$(command -v cy)"` on your Cargo build before using the Keychain features.
Install `git` and [sops](https://github.com/getsops/sops) 3.10 or later when setting up a box outside Homebrew.
Follow the [setup walkthrough](setup.md) for box configuration and [hub setup](guide.md#remote-approvals) for running the service.

## Verify the downloads

For the initial 0.1.0 macOS ZIP, put the archive next to `SHA256SUMS.txt` and run `shasum -a 256 -c SHA256SUMS.txt`. After extraction, run:

```sh
codesign --verify --deep --strict Cylinder.app
xcrun stapler validate Cylinder.app
spctl --assess --type execute --verbose=2 Cylinder.app
```

For complete releases, download `SHA256SUMS`, `SHA256SUMS.sigstore.json`, and your chosen artifact. Set `tag` and `asset` to the release tag and downloaded filename:

```sh
repo=tolgaerdonmez/cylinder
tag=v0.1.1
asset=Cylinder-0.1.1-macos-universal.dmg

cosign verify-blob --bundle SHA256SUMS.sigstore.json \
  --certificate-identity "https://github.com/$repo/.github/workflows/release.yml@refs/tags/$tag" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com SHA256SUMS

awk -v asset="$asset" '$2 == asset { print; found++ } END { exit(found != 1) }' SHA256SUMS > asset.sha256 &&
  shasum -a 256 -c asset.sha256

gh attestation verify "$asset" --repo "$repo" \
  --signer-workflow "$repo/.github/workflows/release.yml" \
  --source-ref "refs/tags/$tag"
```

Apple notarization submissions appear in `cylinder-notarization-<version>.json`.
The DMG and included app have stapled tickets. For bare CLI or plugin executables, macOS can look up the notarization ticket online. Developer ID signatures identify Nadas Labs’ team `5J34WDGQ2N`.

## Axi plugin

Choose the direct URL for `axi-<plugin-version>-<os>-<arch>.tar.gz` on the release page.
Names use `macos` or `linux` and `arm64` or `x86_64`.
Verify the download as above, then install the extracted bundle with `cy plugin add <directory>`, or give `cy plugin add` the versioned URL.
Follow the [plugin approval instructions](guide.md#agent-interface-cy-axi).

## Update or uninstall

```sh
brew update
brew upgrade --cask tolgaerdonmez/cylinder/cylinder
brew upgrade tolgaerdonmez/cylinder/cylinder-cli
```

If you use the macOS Keychain root, run `cy keychain trust` after replacing `cy` and approve the prompt.
For manual installs, replace the current app or executables with verified release files. Stop any running hub before replacing its binary.
Update axi with `cy plugin upgrade axi <directory-or-versioned-url>`. Update Nix installs through your Nix profile or NixOS configuration.
Use `brew uninstall --cask cylinder` or `brew uninstall cylinder-cli` to remove the Homebrew packages.

## Publish a complete desktop release

1. Enable immutable releases in the Cylinder repository. Protect `v*` tags and create the `release`, `release-publication`, and `homebrew` GitHub environments. Restrict deployments to protected version tags and require release approval where GitHub supports the setting.
2. In the `release` environment, add `DEVELOPER_ID_P12` (base64 of an exportable Developer ID Application PKCS#12 for team `5J34WDGQ2N`), `DEVELOPER_ID_PASSWORD` (its export password), `APPLE_NOTARY_KEY` (the complete team App Store Connect API private key text), `APPLE_NOTARY_KEY_ID`, and `APPLE_NOTARY_ISSUER`. Create the Developer ID identity from a CSR and export the certificate with its private key from Keychain Access. Enter values directly as environment secrets.
3. In the `homebrew` environment, set `HOMEBREW_TAP_TOKEN` to a fine-grained token scoped to `tolgaerdonmez/homebrew-cylinder` with Contents read/write.
4. Match the root Cargo version and Mac marketing version. Run the Desktop release workflow manually for the unsigned Rust matrix. After the change is merged and CI is green on the main commit, tag that commit with the corresponding `vX.Y.Z`.
5. Approve signing. Review Apple submission IDs and verify the exact downloadable bytes on a SIP-enabled Mac. Exercise a fresh quarantined install, a same-team upgrade, a downgrade, CLI Keychain trust, and Mac app pairing. Approve publication after this check. The Homebrew job updates the tap after the immutable release is live and the packages pass audit and installation smoke tests.

If uploading the draft fails, inspect the draft and the failed workflow before retrying. Corrections to published releases use a new version.
