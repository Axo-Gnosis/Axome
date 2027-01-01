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

  # `identityFile` is symlinked to `server.pem` instead of written here so
  # identity-only users keep an app-writable `server.jsonc`.
  serviceConfig =
    lib.optionalAttrs cfg.service.network {
      network = true;
      inherit (cfg.service) listen;
    }
    // service.toServerConfig cfg.service;

  # Integrated Home Manager can detect the NixOS system unit. Standalone users sharing
  # that account must set `programs.axome.service.enable = false` themselves.
  systemServer = args.osConfig.services.axome-server or { };
  systemManaged = systemServer.enable or false && systemServer.user == config.home.username;
  settingsDir = "${config.xdg.configHome}/axome";
in
{
  options.programs.axome = {
    enable = lib.mkEnableOption "Axome desktop, CLI, and user service";

    desktop = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Install the Axome desktop app. Set to `false` on headless or CLI-only setups.";
      };

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-desktop-unwrapped;
        defaultText = lib.literalExpression "self.packages.<system>.axome-desktop-unwrapped";
        description = "Axome desktop package to install when `programs.axome.desktop.enable` is true.";
      };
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

    service = service.serverOptions // {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = (cfg.desktop.enable || cfg.cli.enable) && !systemManaged;
        defaultText = "Enabled with the desktop or CLI unless NixOS runs `services.axome-server` for this user.";
        description = "Install `axome-server` and its systemd user unit.";
      };

      package = lib.mkOption {
        type = lib.types.package;
        default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-server;
        defaultText = lib.literalExpression "self.packages.<system>.axome-server";
        description = "Axome service package to install and run.";
      };

      network = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Accept incoming connections from other machines. Open the UDP port of `listen` in your firewall.";
      };

      startAtLogin = lib.mkEnableOption "starting the Axome user service at login instead of on first use";

      identityFile = service.identityFile // {
        example = lib.literalExpression "config.sops.secrets.axome-identity.path";
        description = ''
          This machine's private key PEM (from `axome-server keygen`). Linked to
          `~/.config/axome/server.pem` (without locking `server.jsonc`). Must be owned by this user
          with mode 0600 or stricter and live outside the Nix store.
        '';
      };
    };

    settings = lib.mkOption {
      type = lib.types.attrsOf (pkgs.formats.json { }).type;
      default = { };
      description = ''
        Global Axome settings written to `~/.config/axome/settings.jsonc` whenever this value
        changes (copied with mode 0600 so the app can still edit it at runtime). Stored in the Nix
        store; do not put secrets here.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages =
      lib.optional cfg.desktop.enable cfg.desktop.package
      ++ lib.optional cfg.cli.enable cfg.cli.package
      ++ lib.optional cfg.service.enable cfg.service.package;

    systemd.user.services.axome-server = lib.mkIf cfg.service.enable {
      Unit = {
        Description = "Axome service";
        After = [ "network.target" ];
        X-SwitchMethod = if cfg.service.restartOnSwitch then "restart" else "keep-old";
      };
      Service = {
        ExecStart =
          "${cfg.service.package}/bin/axome-server serve"
          + lib.optionalString cfg.desktop.enable " --desktop ${cfg.desktop.package}/bin/axome";
        Restart = "on-failure";
        KillMode = "mixed";
      };
      Install.WantedBy = lib.optional cfg.service.startAtLogin "default.target";
    };

    assertions = [
      {
        assertion = cfg.service.coordinator.enable -> cfg.service.network;
        message = "programs.axome.service.coordinator.enable requires programs.axome.service.network = true.";
      }
      {
        assertion = !(systemManaged && cfg.service.enable);
        message = "Disable programs.axome.service.enable: NixOS already runs services.axome-server for this user.";
      }
    ]
    ++ service.serverAssertions "programs.axome.service" cfg.service;

    xdg.configFile = lib.mkMerge [
      (lib.mkIf (cfg.service.identityFile != null) {
        "axome/server.pem".source = config.lib.file.mkOutOfStoreSymlink cfg.service.identityFile;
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
