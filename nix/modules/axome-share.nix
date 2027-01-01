{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.axome-share;
  portOf = address: lib.toInt (lib.last (lib.splitString ":" address));
  service = import ./service-options.nix { inherit lib pkgs; };
  coordinatorRelaySubmodule = service.mkRelaySubmodule {
    urlDescription = "HTTP or HTTPS URL of the coordinator relay.";
    tokenFileDescription = "Absolute path to the relay token file, outside the Nix store. When omitted, a matching URL entry in `services.axome-share.relays` supplies the token.";
    pinDescription = "SHA-256 hash of the relay's DER certificate, in hex.";
  };
  # Holds only public configuration and file paths, never private keys or tokens.
  shareConfig = (pkgs.formats.json { }).generate "axome-share.jsonc" (
    {
      inherit (cfg)
        baseDomain
        httpListen
        listen
        portMapping
        trustedProxies
        ;
      limits = {
        inherit (cfg.limits)
          maxArtifactBytes
          maxFilesPerArtifact
          maxTotalBytes
          maxVersionsPerArtifact
          allowNeverExpire
          unlockAttemptsPerMinute
          ;
      };
    }
    // service.networkToConfig { authorizedKeysName = "axome-share-authorized-keys"; } cfg
    // lib.optionalAttrs (cfg.identityFile != null) { inherit (cfg) identityFile; }
    // lib.optionalAttrs (cfg.coordinator != null) {
      coordinator = {
        inherit (cfg.coordinator) id addresses;
        relays = service.cleanRelays cfg.coordinator.relays;
      };
    }
  );
  cli = pkgs.writeShellScriptBin "axome-share" ''
    set -- \
      ${cfg.package}/bin/axome-share \
      --config ${shareConfig} \
      --config-dir ${lib.escapeShellArg cfg.dataDir} \
      --data-dir ${lib.escapeShellArg cfg.dataDir} \
      "$@"
    if [ "$EUID" -eq 0 ]; then
      exec ${pkgs.util-linux}/bin/runuser -u ${lib.escapeShellArg cfg.user} -g ${lib.escapeShellArg cfg.group} -- "$@"
    fi
    exec "$@"
  '';
in
{
  options.services.axome-share = {
    enable = lib.mkEnableOption "Axome standalone artifact hosting daemon";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.axome-share;
      defaultText = lib.literalExpression "self.packages.<system>.axome-share";
      description = "Axome share package to use.";
    };

    user = lib.mkOption {
      type = lib.types.str;
      default = "axome-share";
      description = "System user under which `axome-share` runs.";
    };

    group = lib.mkOption {
      type = lib.types.str;
      default = "axome-share";
      description = "System group under which `axome-share` runs.";
    };

    dataDir = lib.mkOption {
      type = lib.types.strMatching "/.+";
      default = "/var/lib/axome-share";
      description = "Directory where `axome-share` stores its config, keys, metadata, and artifact blobs.";
    };

    baseDomain = lib.mkOption {
      type = lib.types.str;
      example = "share.example.org";
      description = "Wildcard base domain under which artifacts are served as `<slug>.<baseDomain>`.";
    };

    httpListen = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1:7425";
      description = "TCP address and port for the public read-only HTTP server.";
    };

    listen = service.options.listen // {
      default = "0.0.0.0:7424";
      description = "UDP address and port for the iroh control plane.";
    };

    relays = service.options.relays // {
      description = "Relays for reaching publishers and coordinators across networks.";
    };

    portMapping = service.options.portMapping // {
      description = "Ask the router to forward the iroh listen port using UPnP, PCP or NAT-PMP.";
    };

    advertiseAddress = service.options.advertiseAddress // {
      description = "Extra `host:port` address to advertise in pairing links.";
    };

    inherit (service) identityFile;

    authorizedKeys = service.options.authorizedKeys // {
      description = "Publisher Machine IDs (`axome-server id`) admitted without pairing, as `<id> [name]`.";
    };

    trustedProxies = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [
        "127.0.0.1/8"
        "::1/128"
      ];
      description = "CIDR ranges allowed to supply `X-Forwarded-Proto` and `X-Forwarded-For` headers.";
    };

    coordinator = lib.mkOption {
      type = lib.types.nullOr (
        lib.types.submodule {
          options = {
            id = lib.mkOption {
              type = lib.types.strMatching "[0-9a-f]{64}";
              description = "Coordinator Machine ID to mirror authorized publishers from.";
            };
            addresses = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
              description = "Direct `host:port` address hints for reaching the coordinator.";
            };
            relays = lib.mkOption {
              type = lib.types.listOf coordinatorRelaySubmodule;
              default = [ ];
              description = "Relays for reaching the coordinator. Provide tokens via `coordinator.relays.*.tokenFile` or inherit them by URL from `services.axome-share.relays`.";
            };
          };
        }
      );
      default = null;
      description = "Optional coordinator whose authorized publishers are mirrored into `publishers.json`.";
    };

    limits = {
      maxArtifactBytes = lib.mkOption {
        type = lib.types.ints.positive;
        default = 25 * 1024 * 1024;
        description = "Maximum total uncompressed size per artifact version in bytes.";
      };
      maxFilesPerArtifact = lib.mkOption {
        type = lib.types.ints.positive;
        default = 500;
        description = "Maximum number of files per artifact version.";
      };
      maxTotalBytes = lib.mkOption {
        type = lib.types.ints.positive;
        default = 1024 * 1024 * 1024;
        description = "Maximum total bytes of active referenced blobs stored on disk.";
      };
      maxVersionsPerArtifact = lib.mkOption {
        type = lib.types.nullOr lib.types.ints.unsigned;
        default = 10;
        description = "Maximum versions kept per artifact (`0` = overwrite only, `null` = unlimited).";
      };
      allowNeverExpire = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Whether publishers may create artifacts with no expiration.";
      };
      unlockAttemptsPerMinute = lib.mkOption {
        type = lib.types.ints.positive;
        default = 10;
        description = "Per-`(artifact, visitor IP)` password unlock attempts allowed per minute.";
      };
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the configured iroh UDP port in the firewall.";
    };

    openHttpFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the configured public HTTP TCP port in the firewall.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.baseDomain != "";
        message = "services.axome-share.baseDomain must be set.";
      }
      {
        assertion = cfg.user == "axome-share" || builtins.hasAttr cfg.user config.users.users;
        message = "services.axome-share.user must name a configured NixOS user.";
      }
      {
        assertion = cfg.group == "axome-share" || builtins.hasAttr cfg.group config.users.groups;
        message = "services.axome-share.group must name a configured NixOS group.";
      }
    ];

    users.groups.${cfg.group} = lib.mkIf (cfg.group == "axome-share") { };
    users.users.${cfg.user} = lib.mkIf (cfg.user == "axome-share") {
      isSystemUser = true;
      inherit (cfg) group;
      home = cfg.dataDir;
    };

    systemd.tmpfiles.rules = lib.mkIf (cfg.dataDir != "/var/lib/axome-share") [
      "d ${cfg.dataDir} 0700 ${cfg.user} ${cfg.group} -"
    ];

    environment.systemPackages = [ cli ];
    networking.firewall.allowedUDPPorts = lib.mkIf cfg.openFirewall [ (portOf cfg.listen) ];
    networking.firewall.allowedTCPPorts = lib.mkIf cfg.openHttpFirewall [ (portOf cfg.httpListen) ];

    systemd.services.axome-share = {
      description = "Axome standalone artifact hosting daemon";
      wantedBy = [ "multi-user.target" ];
      after = [ "network.target" ];
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/axome-share --config ${shareConfig} --config-dir ${lib.escapeShellArg cfg.dataDir} --data-dir ${lib.escapeShellArg cfg.dataDir} serve";
        Restart = "on-failure";
        User = cfg.user;
        Group = cfg.group;
        StateDirectory = lib.mkIf (cfg.dataDir == "/var/lib/axome-share") "axome-share";
        StateDirectoryMode = lib.mkIf (cfg.dataDir == "/var/lib/axome-share") "0700";
        ReadWritePaths = lib.mkIf (cfg.dataDir != "/var/lib/axome-share") [ cfg.dataDir ];
        ProtectSystem = "strict";
        ProtectHome = true;
        NoNewPrivileges = true;
        PrivateTmp = true;
        PrivateDevices = true;
      };
    };
  };
}
