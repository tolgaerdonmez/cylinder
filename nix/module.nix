# cylinder's NixOS module (K-3, K-3a): a dedicated `cylinder` user owns root material and
# cylinder's state, and the configured users reach it only through one sudo rule that runs the
# stable `cy-priv` without arguments.
#
#   imports = [ cylinder.nixosModules.cylinder ];
#   services.cylinder = {
#     enable = true;
#     box = "devbox";                     # its GitHub App is <owner>-devbox
#     users = [ "ada" ];                  # may run cy-priv (orchestrator, agents, owner over SSH)
#     orchestrators = [ "ada" ];          # may grant, end, run and approve with a quote
#     ownerKey = "<64 hex>";              # `cy secret owner-key init` on the owner's machine
#     settings = { identity = { name = "…"; email = "…"; }; plugins.github-app.config = { … }; };
#   };
#
# Layout: /etc/cylinder/cylinder.toml (from the options), /var/lib/cylinder (state and root
# material, 0700 cylinder), /run/cylinder/{workspaces,run} (tmpfs, setgid cylinder-agents: jobs
# read their workspace and hold their run lock, never write either).
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.cylinder;
  toml = pkgs.formats.toml { };
  sw = "/run/current-system/sw/bin";
  settings = lib.recursiveUpdate {
    box = cfg.box;
    priv = {
      inherit (cfg) orchestrators;
      path = sw;
    };
    workspace.cy = "${sw}/cy";
    plugins.secrets-sops.config = {
      sops = "${pkgs.sops}/bin/sops";
    }
    // lib.optionalAttrs (cfg.ownerKey != null) { owner_key = cfg.ownerKey; };
  } cfg.settings;
in
{
  options.services.cylinder = {
    enable = lib.mkEnableOption "cylinder with its root material and state owned by the cylinder user";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "cylinder.packages.\${system}.default";
      description = "The cylinder package (provides `cy` and `cy-priv`).";
    };

    box = lib.mkOption {
      type = lib.types.strMatching "[a-z0-9-]{1,40}";
      description = "This box's name; its own GitHub App is named `<owner>-<box>`.";
    };

    users = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = ''
        Users who may run `cy-priv` through sudo: the orchestrator, the agent users and the
        owner's SSH user (for `cy box add`, `cy github setup|login|rotate --ssh` and
        `cy box remove` from the owner's machine). They also join `cylinder-agents`, so they
        can read their grant workspaces.
      '';
    };

    orchestrators = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Users who may grant, end, run and approve with a quote (`[priv] orchestrators`).";
    };

    ownerKey = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "[0-9a-f]{64}");
      default = null;
      description = ''
        The owner signing key's public half (hex, printed by `cy secret owner-key init`): the box
        accepts requests from the owner's machine and secret manifests signed with it.
      '';
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      description = "More of `/etc/cylinder/cylinder.toml`: `[identity]`, `[grants]`, `[plugins.github-app.config]` and so on.";
    };
  };

  config = lib.mkIf cfg.enable {
    users.users.cylinder = {
      isSystemUser = true;
      group = "cylinder";
      home = "/var/lib/cylinder";
      description = "cylinder root material and state";
      # cy-priv sets each new workspace directory's mode; chmod by a user outside the
      # directory's group clears its setgid bit, and the workspace's files would then belong to
      # `cylinder` rather than `cylinder-agents`, unreadable for the jobs.
      extraGroups = [ "cylinder-agents" ];
    };
    users.groups.cylinder = { };
    users.groups.cylinder-agents.members = cfg.users;

    environment.systemPackages = [
      cfg.package
      pkgs.git
      pkgs.sops
    ];

    environment.etc."cylinder/cylinder.toml".source = toml.generate "cylinder.toml" settings;

    systemd.tmpfiles.rules = [
      "d /var/lib/cylinder 0700 cylinder cylinder - -"
      "d /run/cylinder 0755 root root - -"
      "d /run/cylinder/workspaces 2750 cylinder cylinder-agents - -"
      "d /run/cylinder/run 2750 cylinder cylinder-agents - -"
    ];

    # The only way in: the stable path, no arguments (`""`), no wildcard, no SETENV.
    security.sudo.extraRules = lib.mkIf (cfg.users != [ ]) [
      {
        inherit (cfg) users;
        runAs = "cylinder";
        commands = [
          {
            command = "${sw}/cy-priv \"\"";
            options = [ "NOPASSWD" ];
          }
        ];
      }
    ];

    # The lifecycle backstop at boot (L-7): ends grants whose `cy run` wrapper died.
    systemd.services.cylinder-gc = {
      description = "cylinder lifecycle backstop";
      wantedBy = [ "multi-user.target" ];
      after = [
        "systemd-tmpfiles-setup.service"
        "network-online.target"
      ];
      wants = [ "network-online.target" ];
      serviceConfig = {
        Type = "oneshot";
        User = "cylinder";
        Group = "cylinder";
        UMask = "0027";
        StandardInput = "data";
        StandardInputText = ''{"v":1,"op":"gc"}'';
        ExecStart = "${cfg.package}/bin/cy-priv";
      };
    };
  };
}
