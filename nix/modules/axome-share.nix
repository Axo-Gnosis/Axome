{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.axome-share;
  service = import ./service-options.nix { inherit lib pkgs; };

  # Holds only public configuration and secret file paths, never key material or tokens.
  shareConfig = (pkgs.formats.json { }).generate "axome-share.jsonc" (
    {
      inherit (cfg)
        baseDomain
        listen
        portMapping
        ;
      httpListen = cfg.http.listen;
      trustedProxies = cfg.http.trustedProxies;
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
    // lib.optionalAttrs (cfg.follow != null) {
      coordinator = {
        inherit (cfg.follow) id addresses;
        relays = service.cleanRelays cfg.follow.relays;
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
      type = lib.types.nonEmptyStr;
      example = "share.example.org";
      description = "Wildcard base domain under which artifacts are served as `<slug>.<baseDomain>`.";
    };

    inherit (service) identityFile;

    listen = service.networkOptions.listen // {
      default = "0.0.0.0:7424";
      description = "UDP `host:port` address for the iroh control plane.";
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Whether to open the configured iroh UDP port (`listen`) in the firewall.";
    };

    relays = service.networkOptions.relays // {
      description = "Iroh relays for reaching publishers and coordinators across networks.";
    };

    portMapping = service.networkOptions.portMapping // {
      description = "Ask the router to forward the iroh listen port using UPnP, PCP, or NAT-PMP.";
    };

    advertiseAddress = service.networkOptions.advertiseAddress // {
      description = "Extra `host:port` hint to advertise in pairing links.";
    };

    authorizedKeys = service.authorizedKeys // {
      description = "Static publisher machine IDs (`axome-server id`) admitted without pairing, keyed by name (`{ name = \"<64-hex-id>\"; }`).";
    };

    follow = service.mkFollowOption {
      includeRelays = true;
      nameRequired = false;
      description = ''
        Coordinator whose fleet members are mirrored into `publishers.json` as authorized publishers.
        Uses the same shape as `services.axome-server.follow` (optional `name` is ignored, plus
        optional coordinator-specific `relays`). Register this share host in the coordinator's
        `shareHosts` (or pair once with fleet sharing) so the coordinator allows publisher sync.
      '';
    };

    http = {
      listen = lib.mkOption {
        type = service.hostPort;
        default = "127.0.0.1:7425";
        description = "TCP `host:port` address for the public read-only HTTP server.";
      };

      openFirewall = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Whether to open the public HTTP TCP port (`http.listen`) in the firewall.";
      };

      trustedProxies = lib.mkOption {
        type = lib.types.listOf lib.types.str;
        default = [
          "127.0.0.1/8"
          "::1/128"
        ];
        description = "CIDR ranges allowed to supply `X-Forwarded-Proto` and `X-Forwarded-For` headers.";
      };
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
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.user == "axome-share" || builtins.hasAttr cfg.user config.users.users;
        message = "services.axome-share.user must name a configured NixOS user.";
      }
      {
        assertion = cfg.group == "axome-share" || builtins.hasAttr cfg.group config.users.groups;
        message = "services.axome-share.group must name a configured NixOS group.";
      }
      (service.authorizedKeysAssertion "services.axome-share" cfg)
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
    networking.firewall.allowedUDPPorts = lib.mkIf cfg.openFirewall [ (service.portOf cfg.listen) ];
    networking.firewall.allowedTCPPorts = lib.mkIf cfg.http.openFirewall [
      (service.portOf cfg.http.listen)
    ];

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
