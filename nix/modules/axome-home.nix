{ self }:
args@{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.axome;
  service = import ./service-options.nix { inherit lib pkgs; };
  serviceConfig =
    lib.optionalAttrs cfg.service.network {
      network = true;
      inherit (cfg.service) listen;
    }
    // service.toConfig cfg.service;
  # Integrated Home Manager can see the system unit. Standalone users sharing
  # its account must set programs.axome.service.enable = false themselves.
  systemServer = args.osConfig.services.axome-server or { };
  systemManaged = systemServer.enable or false && systemServer.user == config.home.username;
  settingsDir = "${config.xdg.configHome}/axome";
in
{
  options.programs.axome = {
    enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Whether to install Axome and manage its settings when this module is imported.";
    };

    package = lib.mkOption {
      type = lib.types.nullOr lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-desktop-unwrapped;
      defaultText = lib.literalExpression "self.packages.<system>.axome-desktop-unwrapped";
      description = ''
        Axome desktop package to install. Set to `null` on headless hosts or CLI-only setups
        (e.g. with `programs.axome.cli.enable = true` or `axome-server`, both of which read the
        same configuration files) to skip installing the desktop app.
      '';
    };

    cli = {
      enable = lib.mkEnableOption "the Axome terminal client (`axome-cli`)";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-cli;
        defaultText = lib.literalExpression "self.packages.<system>.axome-cli";
        description = "Axome CLI package to install when `programs.axome.cli.enable` is true.";
      };
    };

    service = service.options // {
      network = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Accept connections from other machines. Open the UDP port of `listen` in your firewall.";
      };

      enable = lib.mkOption {
        type = lib.types.bool;
        default = (cfg.package != null || cfg.cli.enable) && !systemManaged;
        defaultText = "Enabled with the desktop or CLI unless NixOS runs the service for this user.";
        description = "Install the Axome service and its on-demand systemd user unit.";
      };

      startAtLogin = lib.mkEnableOption "starting the Axome service at login instead of on first use";

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-server;
        defaultText = lib.literalExpression "self.packages.<system>.axome-server";
        description = "Axome service package to install and run.";
      };
    };

    settings = lib.mkOption {
      type = lib.types.attrsOf (pkgs.formats.json { }).type;
      default = { };
      description = "Global Axome settings. Stored in the Nix store; do not put secrets here.";
    };

    identityFile = lib.mkOption {
      type = lib.types.nullOr (lib.types.strMatching "/.+");
      default = null;
      example = lib.literalExpression "config.sops.secrets.axome-identity.path";
      description = ''
        This machine's private key (from `axome-server keygen`), linked to
        `~/.config/axome/server.pem`. Must be mode 0600 or stricter and live outside
        the Nix store. Unset means Axome generates one on first use.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages =
      lib.optional (cfg.package != null) cfg.package
      ++ lib.optional cfg.cli.enable cfg.cli.package
      ++ lib.optional cfg.service.enable cfg.service.package;

    systemd.user.services.axome-server = lib.mkIf cfg.service.enable {
      Unit = {
        Description = "Axome service";
        After = [ "network.target" ];
        # Upgrades must not interrupt active chats or terminals.
        X-SwitchMethod = "keep-old";
      };
      Service = {
        ExecStart =
          "${cfg.service.package}/bin/axome-server serve"
          + lib.optionalString (cfg.package != null) " --desktop ${cfg.package}/bin/axome";
        Restart = "on-failure";
        KillMode = "mixed";
      };
      Install.WantedBy = lib.optional cfg.service.startAtLogin "default.target";
    };

    assertions = [
      {
        assertion = cfg.service.coordinator -> cfg.service.network;
        message = "programs.axome.service.coordinator needs programs.axome.service.network";
      }
      {
        assertion = !(systemManaged && cfg.service.enable);
        message = "Disable programs.axome.service.enable: NixOS already runs axome-server for this user.";
      }
      {
        assertion = cfg.identityFile == null || !lib.hasPrefix builtins.storeDir cfg.identityFile;
        message = "programs.axome.identityFile must not be a Nix store path; the store is world-readable.";
      }
    ];

    xdg.configFile = lib.mkMerge [
      (lib.mkIf (cfg.identityFile != null) {
        "axome/server.pem".source = config.lib.file.mkOutOfStoreSymlink cfg.identityFile;
      })
      (lib.mkIf (cfg.service.enable && serviceConfig != { }) {
        "axome/server.jsonc".source = (pkgs.formats.json { }).generate "axome-server.jsonc" serviceConfig;
      })
      (lib.mkIf (cfg.settings != { }) {
        "axome/settings_source" = {
          text = builtins.toJSON cfg.settings;
          onChange = ''
            coreutils="${pkgs.coreutils}/bin"
            settings_dir=${lib.escapeShellArg settingsDir}
            "$coreutils/mkdir" -p "$settings_dir"
            "$coreutils/chmod" 700 "$settings_dir"
            tmp_file="$("$coreutils/mktemp" "$settings_dir/.settings.jsonc.XXXXXX")"
            "$coreutils/cp" "$settings_dir/settings_source" "$tmp_file"
            "$coreutils/chmod" 600 "$tmp_file"
            "$coreutils/mv" -f "$tmp_file" "$settings_dir/settings.jsonc"
          '';
        };
      })
    ];
  };
}
