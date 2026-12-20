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
  portOf = address: lib.toInt (lib.last (lib.splitString ":" address));
  service = import ./service-options.nix { inherit lib pkgs; };
  # Holds only public configuration and file paths, never a private key.
  serverConfig = (pkgs.formats.json { }).generate "axome-server.jsonc" (
    {
      network = true;
      inherit (cfg) listen supervision;
      # A system service has no desktop session to show a tray in.
      tray = false;
    }
    // service.toConfig cfg
    // lib.optionalAttrs (cfg.identityFile != null) { inherit (cfg) identityFile; }
  );
  # Use the same configuration for the service and shell commands (`pair`, `id`).
  cli = pkgs.writeShellScriptBin "axome-server" ''
    exec ${cfg.package}/bin/axome-server --config ${serverConfig} "$@"
  '';
in
{
  options.services.axome-server = service.options // {
    inherit (service) identityFile;

    enable = lib.mkEnableOption "Axome remote workspace server";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-server;
      defaultText = lib.literalExpression "self.packages.<system>.axome-server";
      description = "Axome server package to use.";
    };

    user = lib.mkOption {
      type = lib.types.strMatching "[a-z_][a-z0-9_-]*[$]?";
      description = "Existing user account that owns the server identity and data.";
    };

    supervision = lib.mkOption {
      type = lib.types.enum [
        "processGroup"
        "cgroup"
      ];
      default = "cgroup";
      description = "Command process supervision; cgroup enables systemd delegation.";
    };

    xdgConfigHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "XDG config home for the server; use the same path as the user's shell when customized.";
    };

    xdgDataHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "XDG data home for the server; use the same path as the user's shell when customized.";
    };

    xdgCacheHome = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      description = "XDG cache home for the server; use the same path as the user's shell when customized.";
    };

    extraPackages = lib.mkOption {
      type = lib.types.listOf lib.types.package;
      default = [ ];
      description = "Additional commands available to server-side workspaces and tasks.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the configured UDP port in the firewall.";
    };

    web = service.options.web // {
      openFirewall = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Whether to open the web TCP port in the firewall.";
      };
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = builtins.hasAttr cfg.user config.users.users;
        message = "services.axome-server.user must name a configured NixOS user.";
      }
    ];
    environment.systemPackages = [ cli ];
    networking.firewall.allowedUDPPorts = lib.mkIf cfg.openFirewall [ (portOf cfg.listen) ];
    networking.firewall.allowedTCPPorts = lib.mkIf (cfg.web.enable && cfg.web.openFirewall) [
      (portOf cfg.web.listen)
    ];

    systemd.services.axome-server = {
      description = "Axome remote workspace server";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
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
