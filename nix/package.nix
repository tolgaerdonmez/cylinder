# The cylinder package. Takes a `rustPlatform` built from the toolchain pinned in
# rust-toolchain.toml (see flake.nix); nixpkgs' default rustc may be older than `rust-version`.
{
  lib,
  stdenv,
  rustPlatform,
  rcodesign,
  bun,
  cacert,
  git,
  openssh,
  openssl,
  python3,
  sops,
}:
let
  manifest = builtins.fromTOML (builtins.readFile ../Cargo.toml);
in
rustPlatform.buildRustPackage {
  pname = "cylinder";
  inherit (manifest.package) version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../clippy.toml
      ../rustfmt.toml
      ../crates
      ../examples
      ../plugins
      ../sdk
      ../src
      ../tests
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Install `cy`, `cy-priv`, the approval hub `cy-hub` and the axi plugin; test the whole workspace, in a debug build: the
  # privileged interface's tests need its test root, which release builds compile out.
  cargoBuildFlags = [
    "--package"
    "cylinder"
    "--package"
    "cylinder-axi"
    "--package"
    "cylinder-hub"
  ];
  cargoTestFlags = [ "--workspace" ];
  checkType = "debug";

  # The tests run a fake GitHub and plugin-source fixture servers on 127.0.0.1 and drive git
  # (http-backend, local repositories and plugin mirrors), openssl (test App keys), ssh-keygen
  # (agent signing and plugin signatures), sops (the secrets tests), and real TypeScript (bun) and
  # Python plugins (bun also runs the OpenCode plugin `cy axi setup hooks` writes), and the
  # privileged interface's fake ssh (a shell script); rustls needs a CA store in the sandbox.
  nativeCheckInputs = [
    bun
    cacert
    git
    openssh
    openssl
    python3
    sops
  ];
  SSL_CERT_FILE = "${cacert}/etc/ssl/certs/ca-bundle.crt";
  __darwinAllowLocalNetworking = true;
  # The codehash-exec tests create throwaway keychains and sign test programs with
  # /usr/bin/security and /usr/bin/codesign; the build user has no keychain, so they run in the
  # developer's `cargo test` instead.
  CYLINDER_SKIP_MACOS_SECURITY_TESTS = "1";

  # macOS: `cy` runs with the hardened runtime and without get-task-allow, so DYLD_* variables
  # cannot inject code into the process that holds the Keychain root and decrypts bound secrets
  # (measured). That a debugger cannot attach either is Apple's rule for such processes while
  # SIP is on; it was not measured here. Library validation then
  # refuses any non-system dylib from the nix store (they carry no Team ID), so `cy` must link
  # only system libraries: libiconv is the one Rust's std pulls in, and the system copy has the
  # same compatibility version. Any other nix-store dylib fails the build here rather than at
  # run time. The ad-hoc signature (cdhash only, no Apple Developer identity) is what the
  # Keychain item's ACL trusts.
  nativeBuildInputs = lib.optionals stdenv.hostPlatform.isDarwin [ rcodesign ];
  postFixup = lib.optionalString stdenv.hostPlatform.isDarwin ''
    cy=$out/bin/cy
    for dylib in $(otool -L "$cy" | tail -n +2 | awk '{print $1}' | grep '^/nix/store/' || true); do
      case "$(basename "$dylib")" in
        libiconv.2.dylib) install_name_tool -change "$dylib" /usr/lib/libiconv.2.dylib "$cy" ;;
        *)
          echo "cy links $dylib, which library validation refuses under the hardened runtime" >&2
          exit 1
          ;;
      esac
    done
    if otool -L "$cy" | tail -n +2 | grep -q '/nix/store/'; then
      echo "cy still links a nix-store dylib" >&2
      exit 1
    fi
    rcodesign sign --code-signature-flags runtime "$cy"
  '';
  doInstallCheck = stdenv.hostPlatform.isDarwin;
  # The signed binary must start (library validation passes), carry the runtime flag and pass
  # its own hardening check.
  installCheckPhase = ''
    runHook preInstallCheck
    $out/bin/cy --version
    rcodesign print-signature-info $out/bin/cy | grep -q 'runtime'
    # `cy` sees itself hardened, so its Keychain, bind and exec commands do not refuse.
    report=$(CYLINDER_STATE_DIR=$TMPDIR/cy-state CYLINDER_CONFIG_DIR=$TMPDIR/cy-config \
      $out/bin/cy doctor --offline 2>&1 || true)
    if ! grep -q '^cy: hardened ' <<<"$report"; then
      # With SIP off (GitHub's macOS runners) the kernel does not enforce the hardened runtime,
      # so a runtime-signed `cy` never gets CS_HARD. Only there, and only for that reason, the
      # signature checked above is accepted; with SIP on (or unknown) the check stays strict.
      if /usr/bin/csrutil status 2>/dev/null | grep -q '^System Integrity Protection status: disabled\.$' &&
        grep -q '^cy: not hardened (this cy lacks CS_HARD ' <<<"$report"; then
        echo "SIP is off, so the kernel does not enforce the hardened runtime; the runtime-signed cy is accepted" >&2
      else
        echo "$report" >&2
        exit 1
      fi
    fi
    runHook postInstallCheck
  '';

  # The axi plugin is not a command of its own: `cy-axi bundle` writes the directory
  # `cy plugin add` installs (manifest, binary, skill, TOON notice).
  postInstall = ''
    $out/bin/cy-axi bundle $out/share/cylinder/plugins/axi
    rm $out/bin/cy-axi
  '';

  meta = {
    inherit (manifest.package) description;
    mainProgram = "cy";
    license = with lib.licenses; [
      mit
      asl20
    ];
    platforms = lib.platforms.darwin ++ lib.platforms.linux;
  };
}
