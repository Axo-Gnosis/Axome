# Shared option definitions, types, assertions, and JSON config builders for
# `services.axome-server`, `programs.axome.service`, and `services.axome-share`.
{ lib, pkgs }:
let
  inherit (lib)
    mkEnableOption
    mkOption
    optionalAttrs
    types
    ;

  # The Nix store is world-readable, so secrets must always live outside it.
  secretPath =
    types.addCheck (types.strMatching "/.+") (path: !lib.hasPrefix builtins.storeDir path)
    // {
      description = "absolute path outside the Nix store";
    };

  machineId = types.strMatching "[0-9a-f]{64}" // {
    description = "64-character lowercase hex machine ID";
  };

  machineName = types.strMatching "[A-Za-z0-9_-]+" // {
    description = "machine name matching [A-Za-z0-9_-]+";
  };

  hostPort = types.strMatching "(\\[[0-9a-fA-F:]+]|[^:]+):[0-9]+" // {
    description = "`host:port` address (bracket IPv6 addresses, e.g. `[::]:7420`)";
  };

  portOf = address: lib.toInt (lib.last (lib.splitString ":" address));

  isValidName = name: builtins.match "[A-Za-z0-9_-]+" name != null;

  hasUniqueValues =
    attrs:
    let
      vals = builtins.attrValues attrs;
    in
    builtins.length vals == builtins.length (lib.unique vals);

  mkRelaySubmodule =
    {
      urlDescription ? "HTTP or HTTPS URL of the iroh relay.",
      tokenFileDescription ? "Absolute path to the relay token file, outside the Nix store.",
      pinDescription ? "SHA-256 hash of the relay's DER certificate, in hex. Required for self-signed certificates.",
    }:
    types.submodule {
      options = {
        url = mkOption {
          type = types.str;
          example = "https://relay.example.org";
          description = urlDescription;
        };
        tokenFile = mkOption {
          type = types.nullOr secretPath;
          default = null;
          description = tokenFileDescription;
        };
        pin = mkOption {
          type = types.nullOr (types.strMatching "[0-9a-fA-F:]{64,95}");
          default = null;
          description = pinDescription;
        };
        quicPort = mkOption {
          type = types.nullOr types.port;
          default = null;
          description = "QUIC address discovery port (default 7842, ignored for HTTP).";
        };
      };
    };

  relay = mkRelaySubmodule { };
  cleanRelays = map (lib.filterAttrs (_: value: value != null));

  mkFollowOption =
    {
      includeRelays ? false,
      nameRequired ? true,
      description ? ''
        Coordinator to follow automatically without a pairing link.
        Mutually exclusive with `coordinator.enable = true`.
      '',
    }:
    mkOption {
      type = types.nullOr (
        types.submodule {
          options = {
            id = mkOption {
              type = machineId;
              description = "Coordinator's 64-hex machine ID (`axome-server id`).";
            };
            name = mkOption (
              {
                type = if nameRequired then machineName else types.nullOr machineName;
                example = "nimbus";
                description =
                  if nameRequired then
                    "Local display name for the coordinator."
                  else
                    "Optional display name (ignored by `axome-share`, accepted so the same attrset can be shared with `axome-server`).";
              }
              // optionalAttrs (!nameRequired) { default = null; }
            );
            addresses = mkOption {
              type = types.listOf hostPort;
              default = [ ];
              example = [ "nimbus.lan:7420" ];
              description = "Optional direct `host:port` hints; omit or leave empty when using a shared relay.";
            };
          }
          // optionalAttrs includeRelays {
            relays = mkOption {
              type = types.listOf (mkRelaySubmodule {
                urlDescription = "HTTP or HTTPS URL of the coordinator relay.";
                tokenFileDescription = "Absolute path to the relay token file, outside the Nix store. When omitted, a matching URL entry in top-level `relays` supplies the token.";
                pinDescription = "SHA-256 hash of the relay's DER certificate, in hex.";
              });
              default = [ ];
              description = "Optional relays specifically for reaching the coordinator.";
            };
          };
        }
      );
      default = null;
      inherit description;
    };

  shareHostSubmodule = types.submodule {
    options = {
      id = mkOption {
        type = machineId;
        description = "Share host's 64-hex machine ID (`axome-share id`).";
      };
      baseDomain = mkOption {
        type = types.nonEmptyStr;
        example = "share.example.org";
        description = "Public wildcard base domain served by this `axome-share` host.";
      };
      addresses = mkOption {
        type = types.listOf hostPort;
        default = [ ];
        example = [ "share.lan:7424" ];
        description = "Optional direct `host:port` hints for the `axome-share` iroh control plane.";
      };
      relays = mkOption {
        type = types.listOf relay;
        default = [ ];
        description = "Optional relays for reaching this share host.";
      };
    };
  };

  identityFile = mkOption {
    type = types.nullOr secretPath;
    default = null;
    example = "/run/secrets/axome-identity";
    description = ''
      This machine's private key PEM (from `axome-server keygen` or `axome-share keygen`).
      Must be owned by the service user with mode 0600 or stricter and live outside the Nix store
      (e.g. sops-nix or agenix). Unset generates one in the config directory on first start.
    '';
  };

  authorizedKeys = mkOption {
    type = types.attrsOf machineId;
    default = { };
    example = {
      laptop = "<64 hex digits>";
    };
    description = ''
      Peers admitted without pairing, keyed by name (`{ name = "<64-hex-id>"; }`).
      Read-only in the app. On a coordinator, these are direct grants only and are not
      automatically added to `coordinator.members`.
    '';
  };

  networkToConfig =
    {
      authorizedKeysName ? "axome-authorized-keys",
    }:
    cfg:
    optionalAttrs (cfg.relays != [ ]) {
      relays = cleanRelays cfg.relays;
    }
    // optionalAttrs (cfg.advertiseAddress != null) { inherit (cfg) advertiseAddress; }
    // optionalAttrs (cfg.authorizedKeys != { }) {
      authorizedKeysFile = toString (
        pkgs.writeText authorizedKeysName (
          lib.concatStrings (lib.mapAttrsToList (name: id: "${id} ${name}\n") cfg.authorizedKeys)
        )
      );
    };

  authorizedKeysAssertion = prefix: cfg: {
    assertion = lib.all isValidName (builtins.attrNames cfg.authorizedKeys);
    message = "${prefix}.authorizedKeys names must match [A-Za-z0-9_-]+.";
  };

  # Options shared by every Axome iroh daemon (`axome-server`, `programs.axome.service`, `axome-share`).
  networkOptions = {
    inherit identityFile authorizedKeys;

    listen = mkOption {
      type = hostPort;
      default = "0.0.0.0:7420";
      description = "UDP `host:port` address for incoming connections from other machines.";
    };

    relays = mkOption {
      type = types.listOf relay;
      default = [ ];
      description = "Iroh relays for reaching and being reached by machines on other networks.";
    };

    portMapping = mkOption {
      type = types.bool;
      default = false;
      description = "Ask the router to forward the listen port using UPnP, PCP, or NAT-PMP.";
    };

    advertiseAddress = mkOption {
      type = types.nullOr hostPort;
      default = null;
      example = "workstation.example.org:17420";
      description = "Extra `host:port` hint to advertise to other machines, e.g. a manually forwarded port.";
    };
  };
in
{
  inherit
    hostPort
    portOf
    cleanRelays
    mkFollowOption
    identityFile
    authorizedKeys
    networkOptions
    networkToConfig
    authorizedKeysAssertion
    ;

  # Options shared by `services.axome-server` (NixOS) and `programs.axome.service` (Home Manager).
  serverOptions = networkOptions // {
    coordinator = {
      enable = mkEnableOption "managing the shared fleet machine list on this computer";

      members = mkOption {
        type = types.attrsOf machineId;
        default = { };
        example = {
          norion = "<64 hex digits>";
          rune = "<64 hex digits>";
        };
        description = ''
          Static coordinator roster entries, keyed by machine name (`{ name = "<64-hex-id>"; }`).
          Requires `coordinator.enable = true`. Merged as read-only members alongside dynamically
          joined machines, and automatically authorized to sync without pairing links.
        '';
      };
    };

    follow = mkFollowOption {
      includeRelays = false;
      nameRequired = true;
    };

    shareHosts = mkOption {
      type = types.attrsOf shareHostSubmodule;
      default = { };
      description = ''
        Declarative `axome-share` hosts, keyed by display name (`[A-Za-z0-9_-]+`).
        Read-only in the app. On a coordinator (`coordinator.enable = true`), declared share hosts
        are also distributed to fleet members and authorized to sync publishers without pairing.
      '';
    };

    tray = mkOption {
      type = types.bool;
      default = true;
      description = "Show the desktop tray icon when a panel is available.";
    };

    supervision = mkOption {
      type = types.enum [
        "processGroup"
        "cgroup"
      ];
      default = "processGroup";
      description = "Command process supervision; `cgroup` requires delegated cgroup access.";
    };

    restartOnSwitch = mkOption {
      type = types.bool;
      default = false;
      description = ''
        Whether switching system/Home Manager generations immediately restarts a running
        `axome-server`. Defaults to `false` so upgrades never interrupt active chats or terminals;
        restart the service manually when ready.
      '';
    };

    web = {
      enable = mkEnableOption ''
        the Axome browser frontend. It has no authentication and grants the service user's full
        filesystem and process authority to anyone who can reach it; keep it on loopback or
        behind an authenticating proxy/VPN
      '';
      listen = mkOption {
        type = hostPort;
        default = "127.0.0.1:7421";
        description = "TCP `host:port` address for the browser frontend.";
      };
      allowedOrigins = mkOption {
        type = types.listOf (types.strMatching "https?://[^/]+");
        default = [ ];
        example = [ "https://axome.example.org" ];
        description = ''
          Public origins (`http(s)://host[:port]`) accepted besides localhost, e.g. a reverse proxy
          origin. This is not authentication.
        '';
      };
      assetsDir = mkOption {
        type = types.nullOr types.path;
        default = null;
        description = "Built web frontend directory to serve instead of the bundled one.";
      };
    };
  };

  serverAssertions = prefix: cfg: [
    (authorizedKeysAssertion prefix cfg)
    {
      assertion = cfg.coordinator.members == { } || cfg.coordinator.enable;
      message = "${prefix}.coordinator.members requires ${prefix}.coordinator.enable = true.";
    }
    {
      assertion = !(cfg.coordinator.enable && cfg.follow != null);
      message = "${prefix}.coordinator.enable and ${prefix}.follow cannot both be set.";
    }
    {
      assertion = lib.all isValidName (builtins.attrNames cfg.coordinator.members);
      message = "${prefix}.coordinator.members names must match [A-Za-z0-9_-]+.";
    }
    {
      assertion = hasUniqueValues cfg.coordinator.members;
      message = "${prefix}.coordinator.members contains duplicate machine IDs.";
    }
    {
      assertion = lib.all isValidName (builtins.attrNames cfg.shareHosts);
      message = "${prefix}.shareHosts names must match [A-Za-z0-9_-]+.";
    }
    {
      assertion = hasUniqueValues (lib.mapAttrs (_: host: host.id) cfg.shareHosts);
      message = "${prefix}.shareHosts contains duplicate share host IDs.";
    }
  ];

  # Builds the sparse `server.jsonc` payload for options shared between NixOS and Home Manager.
  # Defaults are omitted so Home Manager leaves `server.jsonc` app-writable when only defaults are used.
  toServerConfig =
    cfg:
    networkToConfig { } cfg
    // optionalAttrs cfg.portMapping { portMapping = true; }
    // optionalAttrs cfg.coordinator.enable { coordinator = true; }
    // optionalAttrs (cfg.coordinator.members != { }) {
      members = cfg.coordinator.members;
    }
    // optionalAttrs (cfg.follow != null) {
      follow = {
        inherit (cfg.follow) id name;
      }
      // optionalAttrs (cfg.follow.addresses != [ ]) { inherit (cfg.follow) addresses; };
    }
    // optionalAttrs (cfg.shareHosts != { }) {
      shareHosts = lib.mapAttrs (
        _: host:
        {
          inherit (host) id baseDomain;
        }
        // optionalAttrs (host.addresses != [ ]) { inherit (host) addresses; }
        // optionalAttrs (host.relays != [ ]) { relays = cleanRelays host.relays; }
      ) cfg.shareHosts;
    }
    // optionalAttrs (!cfg.tray) { tray = false; }
    // optionalAttrs (cfg.supervision != "processGroup") { inherit (cfg) supervision; }
    // optionalAttrs cfg.web.enable {
      web = {
        inherit (cfg.web) listen;
      }
      // optionalAttrs (cfg.web.allowedOrigins != [ ]) { inherit (cfg.web) allowedOrigins; }
      // optionalAttrs (cfg.web.assetsDir != null) { assetsDir = "${cfg.web.assetsDir}"; };
    };
}
