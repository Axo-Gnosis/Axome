{ lib, pkgs }:
let
  inherit (lib) mkOption optionalAttrs types;
  # The store is world-readable, so a secret must never be a store path.
  secretPath =
    types.addCheck (types.strMatching "/.+") (path: !lib.hasPrefix builtins.storeDir path)
    // {
      description = "absolute path outside the Nix store";
    };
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
  networkToConfig =
    {
      authorizedKeysName ? "axome-authorized-keys",
    }:
    cfg:
    optionalAttrs (cfg.relays != [ ]) {
      relays = cleanRelays cfg.relays;
    }
    // optionalAttrs (cfg.advertiseAddress != null) { inherit (cfg) advertiseAddress; }
    // optionalAttrs (cfg.authorizedKeys != [ ]) {
      authorizedKeysFile = toString (
        pkgs.writeText authorizedKeysName (lib.concatMapStrings (key: "${key}\n") cfg.authorizedKeys)
      );
    };
in
{
  inherit
    secretPath
    mkRelaySubmodule
    relay
    cleanRelays
    networkToConfig
    ;
  # Home Manager links this file to `server.pem` instead of writing it to `server.jsonc`, so
  # identity-only users keep an app-writable config. Hence not part of `options`.
  identityFile = mkOption {
    type = types.nullOr secretPath;
    default = null;
    example = "/run/secrets/axome-identity";
    description = ''
      This machine's private key PEM (from `axome-server keygen`). Must be owned by the service
      user with mode 0600 or stricter and live outside the Nix store (e.g. sops-nix/agenix).
      Unset means one is generated in the config directory on first start.
    '';
  };

  options = {
    listen = mkOption {
      type = types.str;
      default = "0.0.0.0:7420";
      description = "UDP address for other machines.";
    };
    relays = mkOption {
      type = types.listOf relay;
      default = [ ];
      description = "Relays for reaching machines on other networks.";
    };
    portMapping = mkOption {
      type = types.bool;
      default = false;
      description = "Ask the router to forward the listen port using UPnP, PCP or NAT-PMP.";
    };
    coordinator = mkOption {
      type = types.bool;
      default = false;
      description = "Keep the shared machine list on this computer.";
    };
    advertiseAddress = mkOption {
      type = types.nullOr types.str;
      default = null;
      description = "Extra `host:port` address to give other machines, for example a forwarded port.";
    };
    authorizedKeys = mkOption {
      type = types.listOf (types.strMatching "[0-9a-f]{64}( .*)?");
      default = [ ];
      description = "Machine IDs (`axome-server id`) admitted without pairing, as `<id> [name]`.";
    };
    web = {
      enable = lib.mkEnableOption ''
        the Axome web frontend. It has no authentication and grants the service user's full
        filesystem and process authority to anyone who can reach it; keep it on loopback or
        behind an authenticating proxy/VPN
      '';
      listen = mkOption {
        type = types.str;
        default = "127.0.0.1:7421";
        description = "TCP address and port for the web frontend.";
      };
      allowedOrigins = mkOption {
        type = types.listOf (types.strMatching "https?://[^/]+");
        default = [ ];
        example = [ "https://axome.example.org" ];
        description = ''
          Public origins (`http(s)://host[:port]`) the web frontend answers to besides localhost,
          for example the address of a reverse proxy. This is not authentication.
        '';
      };
      assetsDir = mkOption {
        type = types.nullOr types.path;
        default = null;
        description = "Built web frontend to serve instead of the one bundled with the service package.";
      };
    };
  };

  toConfig =
    cfg:
    networkToConfig { } cfg
    // optionalAttrs cfg.portMapping { portMapping = true; }
    // optionalAttrs cfg.coordinator { coordinator = true; }
    // optionalAttrs cfg.web.enable {
      web = {
        inherit (cfg.web) listen;
      }
      // optionalAttrs (cfg.web.allowedOrigins != [ ]) { inherit (cfg.web) allowedOrigins; }
      // optionalAttrs (cfg.web.assetsDir != null) { assetsDir = "${cfg.web.assetsDir}"; };
    };
}
