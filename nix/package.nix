# The cylinder package. Takes a `rustPlatform` built from the toolchain pinned in
# rust-toolchain.toml (see flake.nix); nixpkgs' default rustc may be older than `rust-version`.
{ lib, rustPlatform }:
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
      ../src
      ../tests
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Install only `cy`; test the whole workspace.
  cargoBuildFlags = [ "--package" "cylinder" ];
  cargoTestFlags = [ "--workspace" ];

  meta = {
    inherit (manifest.package) description;
    mainProgram = "cy";
    platforms = lib.platforms.darwin ++ lib.platforms.linux;
  };
}
