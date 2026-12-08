# The module refuses a worker that is also an orchestrator: a NixOS system with
# `orchestrators = [ "cylinder-worker" ]` (the default worker) fails its assertion, and the same
# system with another orchestrator passes the module's assertions. Evaluation only.
#
#   nix build .#checks.x86_64-linux.worker-not-orchestrator
{
  self,
  nixpkgs,
  pkgs,
}:
let
  inherit (nixpkgs) lib;
  failed =
    orchestrators:
    let
      system = nixpkgs.lib.nixosSystem {
        modules = [
          self.nixosModules.cylinder
          {
            nixpkgs.hostPlatform = pkgs.stdenv.hostPlatform.system;
            boot.loader.grub.enable = false;
            fileSystems."/" = {
              device = "none";
              fsType = "tmpfs";
            };
            system.stateVersion = "25.11";
            users.users.orch.isNormalUser = true;
            services.cylinder = {
              enable = true;
              box = "devbox";
              inherit orchestrators;
            };
          }
        ];
      };
    in
    map (a: a.message) (lib.filter (a: !a.assertion) system.config.assertions);
  refused = failed [
    "orch"
    "cylinder-worker"
  ];
  accepted = failed [ "orch" ];
  ours = lib.filter (lib.hasPrefix "services.cylinder");
in
assert lib.assertMsg (lib.any (lib.hasInfix "must not be an orchestrator") refused)
  "the module accepted the worker as an orchestrator: ${builtins.toJSON refused}";
assert lib.assertMsg (ours accepted == [ ])
  "the module refused a valid configuration: ${builtins.toJSON accepted}";
pkgs.runCommand "cylinder-worker-not-orchestrator" { } ''
  echo "refused: ${lib.concatStringsSep "; " (ours refused)}" > $out
''
