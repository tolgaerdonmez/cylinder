# cylinder's NixOS module (K-3, K-3a): a dedicated `cylinder` user owns root material and
# cylinder's state, and the configured users reach it only through one sudo rule that runs the
# stable `cy-priv` without arguments. Agent jobs run as a worker user of their own, which is
# never an orchestrator: `cy run` by an orchestrator starts the job as the worker through a
# second sudo rule (orchestrators may run commands as the worker).
#
#   imports = [ cylinder.nixosModules.cylinder ];
#   services.cylinder = {
#     enable = true;
#     box = "devbox";                     # its GitHub App is <owner>-devbox
#     orchestrators = [ "ada" ];          # may grant, end, run and approve with a quote
#     users = [ ];                        # more users who may run cy-priv (the owner over SSH)
#     # worker = "cylinder-worker";       # the user jobs run as (created here)
#     ownerKey = "<64 hex>";              # `cy secret owner-key init` on the owner's machine
#     settings = { identity = { name = "…"; email = "…"; }; plugins.github-app.config = { … }; };
#   };
#
# Layout: /etc/cylinder/cylinder.toml (from the options), /var/lib/cylinder (state and root
# material, 0700 cylinder), /run/cylinder/{workspaces,run} (tmpfs, setgid cylinder-agents: jobs
# read their workspace and hold their run lock, never write either), /var/lib/<worker> (the
# worker's home, 0700).
#
# Remote approvals: once the owner turned them on for this box (`cy approvals enable-box` on their
# machine), `cylinder-sync.timer` lets `cylinder-sync`, a user that may do nothing else, carry what
# cy-priv signed to the owner's hub and the answers back, every minute.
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
  # Everyone who reaches cy-priv: the listed users, the orchestrators and the worker.
  privUsers = lib.unique (cfg.users ++ cfg.orchestrators ++ [ cfg.worker ]);
  # The user of the approvals timer. It is not in `cylinder-agents`: it reads no workspace.
  syncer = "cylinder-sync";
  # sudoers names a user id as `#<n>`; `[priv] orchestrators` as `uid:<n>`.
  sudoUser = u: if lib.hasPrefix "uid:" u then "#" + lib.removePrefix "uid:" u else u;
  settings = lib.recursiveUpdate {
    box = cfg.box;
    priv = {
      inherit (cfg) orchestrators worker;
      inherit syncer;
      path = sw;
      # Jobs find sudo (for cy-priv) in the wrappers, then the worker's and the system's tools.
      worker_path = "/run/wrappers/bin:/etc/profiles/per-user/${cfg.worker}/bin:${sw}";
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
        More users who may run `cy-priv` through sudo, such as the owner's SSH user (for
        `cy box add`, `cy github setup|login|rotate --ssh` and `cy box remove` from the owner's
        machine). The orchestrators and the worker are added on their own. They all join
        `cylinder-agents`, so they can read grant workspaces.
      '';
    };

    orchestrators = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = ''
        Users who may grant, end, run and approve with a quote (`[priv] orchestrators`), and
        start jobs as the worker. Never the worker itself.
      '';
    };

    worker = lib.mkOption {
      type = lib.types.strMatching "[a-z_][a-z0-9_-]{0,31}";
      default = "cylinder-worker";
      description = ''
        The user agent jobs run as (`[priv] worker`). The module creates it as a system user with
        its home in `/var/lib/<worker>`; `cy run` by an orchestrator starts jobs as it, and
        `cy-priv` never treats it as an orchestrator.
      '';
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
    assertions = [
      {
        assertion = !(lib.elem cfg.worker cfg.orchestrators);
        message = "services.cylinder.worker (${cfg.worker}) must not be an orchestrator: jobs run as it and could grant, approve and end other grants";
      }
      {
        assertion = !(lib.elem cfg.worker [
          "root"
          "cylinder"
        ]);
        message = "services.cylinder.worker must not be root or cylinder";
      }
      {
        assertion = !(lib.elem syncer privUsers);
        message = "services.cylinder: ${syncer} only carries approvals and can be neither a user, an orchestrator nor the worker";
      }
    ];

    users.users.${cfg.worker} = {
      isSystemUser = true;
      group = cfg.worker;
      home = "/var/lib/${cfg.worker}";
      createHome = true;
      # Agent harnesses run their tools through $SHELL.
      useDefaultShell = true;
      description = "cylinder agent jobs";
    };
    users.groups.${cfg.worker} = { };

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

    users.users.${syncer} = {
      isSystemUser = true;
      group = syncer;
      description = "carries cylinder's signed approvals to the hub";
    };
    users.groups.${syncer} = { };

    users.groups.cylinder-agents.members = lib.filter (u: !lib.hasPrefix "uid:" u) privUsers;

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

    security.sudo.extraRules = [
      # The only way in: the stable path, no arguments (`""`), no wildcard, no SETENV.
      {
        users = map sudoUser privUsers ++ [ syncer ];
        runAs = "cylinder";
        commands = [
          {
            command = "${sw}/cy-priv \"\"";
            options = [ "NOPASSWD" ];
          }
        ];
      }
    ]
    # Orchestrators start jobs as the worker (`cy run`: sudo -n -u <worker> --preserve-env=… --).
    ++ lib.optional (cfg.orchestrators != [ ]) {
      users = map sudoUser cfg.orchestrators;
      runAs = cfg.worker;
      commands = [
        {
          command = "ALL";
          options = [ "NOPASSWD" ];
        }
      ];
    };

    # Remote approvals: hand the hub what is new and apply what the owner decided. cy-priv signs
    # and checks; this side holds signed bytes and no key.
    systemd.services.cylinder-sync = {
      description = "cylinder approvals sync";
      # Off until the box holds a roster.
      unitConfig.ConditionPathExists = "/var/lib/cylinder/roster.json";
      path = [ "/run/wrappers" ];
      serviceConfig = {
        Type = "oneshot";
        User = syncer;
        Group = syncer;
        ExecStart = "${sw}/cy approvals sync";
        TimeoutStartSec = "2min";
        # 3: the hub is away (a sleeping Mac), which is normal. Anything else fails the unit until
        # a later run works, so `systemctl --failed` shows it.
        SuccessExitStatus = 3;
      };
    };
    systemd.timers.cylinder-sync = {
      description = "cylinder approvals sync, every minute";
      wantedBy = [ "timers.target" ];
      # A calendar timer, because one that counts from the last run never runs again after the
      # condition above failed.
      timerConfig = {
        OnCalendar = "minutely";
        AccuracySec = "5s";
      };
    };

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
