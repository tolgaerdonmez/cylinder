{
  description = "cylinder: scoped keys, secrets and permissions for AI agents";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    { self, nixpkgs, rust-overlay }:
    let
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f (
            import nixpkgs {
              inherit system;
              overlays = [ rust-overlay.overlays.default ];
            }
          )
        );
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          toolchain = pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = toolchain;
            rustc = toolchain;
          };
        in
        {
          default = pkgs.callPackage ./nix/package.nix { inherit rustPlatform; };
        }
      );

      # The `cylinder` user, the sudo rule for `cy-priv` and the runtime directories (K-3).
      nixosModules = {
        cylinder = import ./nix/module.nix self;
        default = self.nixosModules.cylinder;
      };

      # NixOS VM tests; they need a Linux builder.
      checks = nixpkgs.lib.genAttrs [ "aarch64-linux" "x86_64-linux" ] (
        system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          linux-priv = pkgs.testers.runNixOSTest (import ./nix/tests/linux-priv.nix self);
          # The module refuses a worker that is also an orchestrator (evaluation only).
          worker-not-orchestrator = import ./nix/tests/worker-not-orchestrator.nix {
            inherit self nixpkgs pkgs;
          };
        }
      );
    };
}
