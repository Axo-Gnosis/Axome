{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.axome-server;
  home = config.users.users.${cfg.user}.home;
  service = import ./service-options.nix { inherit lib pkgs; };

  # Holds only public configuration and secret file paths, never key material.
  serverConfig = (pkgs.formats.json { }).generate "axome-server.jsonc" (
    {
      network = true;
      inherit (cfg) listen supervision tray;
    }
    // service.toServerConfig cfg
    // lib.optionalAttrs (cfg.identityFile != null) { inherit (cfg) identityFile; }
  );

  dirArgs =
    lib.optionalString (
      cfg.xdgConfigHome != null
    ) " --config-dir ${lib.escapeShellArg "${cfg.xdgConfigHome}/axome"}"
    + lib.optionalString (
      cfg.xdgDataHome != null
    ) " --data-dir ${lib.escapeShellArg "${cfg.xdgDataHome}/axome"}"
    + lib.optionalString (
      cfg.xdgCacheHome != null
    ) " --cache-dir ${lib.escapeShellArg "${cfg.xdgCacheHome}/axome"}";

  # Wrapper shared by systemd and interactive commands (`pair`, `join`, `leave`, `machines`, `id`).
  cli = pkgs.writeShellScriptBin "axome-server" ''
    set -- ${cfg.package}/bin/axome-server --config ${serverConfig}${dirArgs} "$@"
    if [ "$EUID" -eq 0 ]; then
      exec ${pkgs.util-linux}/bin/runuser -u ${lib.escapeShellArg cfg.user} -- "$@"
    fi
    exec "$@"
  '';
in
{
  options.services.axome-server = service.serverOptions // {
    enable = lib.mkEnableOption "Axome remote workspace server";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-server;
      defaultText = lib.literalExpression "self.packages.<system>.axome-server";
      description = "Axome server package to use.";
    };

    user = lib.mkOption {
      type = lib.types.strMatching "[a-z_][a-z0-9_-]*[$]?";
      description = "Existing NixOS user account that owns the server identity, workspaces, and data.";
    };

    tray = service.serverOptions.tray // {
      default = false;
      description = "Show a desktop tray icon (always off by default for a system service).";
    };

    supervision = service.serverOptions.supervision // {
      default = "cgroup";
      description = "Command process supervision; `cgroup` (default on NixOS) enables systemd delegation.";
    };

    xdgConfigHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "Custom `XDG_CONFIG_HOME` for the server (config lives under `<path>/axome`). Match the user's shell if customized.";
    };

    xdgDataHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "Custom `XDG_DATA_HOME` for the server (data lives under `<path>/axome`). Match the user's shell if customized.";
    };

    xdgCacheHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "Custom `XDG_CACHE_HOME` for the server (cache lives under `<path>/axome`). Match the user's shell if customized.";
    };

    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
      description = "Additional packages exposed on `PATH` to server-side workspaces, shells, and tasks.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the configured iroh UDP port (`listen`) in the firewall.";
    };

    web = service.serverOptions.web // {
      openFirewall = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Whether to open the browser frontend TCP port (`web.listen`) in the firewall.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = builtins.hasAttr cfg.user config.users.users;
        message = "services.axome-server.user must name a configured NixOS user.";
      }
    ]
    ++ service.serverAssertions "services.axome-server" cfg;

    environment.systemPackages = [ cli ];
    networking.firewall.allowedUDPPorts = lib.mkIf cfg.openFirewall [ (service.portOf cfg.listen) ];
    networking.firewall.allowedTCPPorts = lib.mkIf (cfg.web.enable && cfg.web.openFirewall) [
      (service.portOf cfg.web.listen)
    ];

    systemd.services.axome-server = {
      description = "Axome remote workspace server";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      restartIfChanged = cfg.restartOnSwitch;
      path = [
        pkgs.git
        pkgs.nix
        pkgs.openssh
        pkgs.fish
        pkgs.bash
        pkgs.coreutils
      ]
      ++ cfg.extraPackages;
      environment = {
        HOME = home;
      }
      // lib.optionalAttrs (cfg.xdgConfigHome != null) {
        XDG_CONFIG_HOME = cfg.xdgConfigHome;
      }
      // lib.optionalAttrs (cfg.xdgDataHome != null) {
        XDG_DATA_HOME = cfg.xdgDataHome;
      }
      // lib.optionalAttrs (cfg.xdgCacheHome != null) {
        XDG_CACHE_HOME = cfg.xdgCacheHome;
      };
      serviceConfig = {
        User = cfg.user;
        WorkingDirectory = home;
        ExecStart = "${cli}/bin/axome-server serve";
        Restart = "on-failure";
        KillMode = "mixed";
        Delegate = cfg.supervision == "cgroup";
      };
    };
  };
}
