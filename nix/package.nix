# The cylinder package. Takes a `rustPlatform` built from the toolchain pinned in
# rust-toolchain.toml (see flake.nix); nixpkgs' default rustc may be older than `rust-version`.
{
  lib,
  rustPlatform,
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
      ../plugins
      ../sdk
      ../src
      ../tests
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Install `cy` and `cy-priv`; test the whole workspace, in a debug build: the privileged
  # interface's tests need its test root, which release builds compile out.
  cargoBuildFlags = [ "--package" "cylinder" ];
  cargoTestFlags = [ "--workspace" ];
  checkType = "debug";

  # The tests run a fake GitHub and plugin-source fixture servers on 127.0.0.1 and drive git
  # (http-backend, local repositories and plugin mirrors), openssl (test App keys), ssh-keygen
  # (agent signing and plugin signatures), sops (the secrets tests), and real TypeScript (bun) and
  # Python plugins, and the privileged interface's fake ssh (a shell script); rustls needs a CA
  # store in the sandbox.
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

  meta = {
    inherit (manifest.package) description;
    mainProgram = "cy";
    platforms = lib.platforms.darwin ++ lib.platforms.linux;
  };
}
