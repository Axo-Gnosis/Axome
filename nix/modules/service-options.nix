{ lib, pkgs }:
let
  inherit (lib) mkOption optionalAttrs types;
  relay = types.submodule {
    options = {
      url = mkOption {
        type = types.str;
        example = "https://relay.example.org";
        description = "HTTP or HTTPS URL of the iroh relay.";
      };
      tokenFile = mkOption {
        type = types.nullOr (types.strMatching "/.+");
        default = null;
        description = "Absolute path to the relay token file. Keep it outside the Nix store.";
      };
      pin = mkOption {
        type = types.nullOr (types.strMatching "[0-9a-fA-F:]{64,95}");
        default = null;
        description = "SHA-256 hash of the relay's DER certificate, in hex. Required for self-signed certificates.";
      };
      quicPort = mkOption {
        type = types.nullOr types.port;
        default = null;
        description = "QUIC address discovery port (default 7842, ignored for HTTP).";
      };
    };
  };
in
{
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
  };

  toConfig =
    cfg:
    optionalAttrs (cfg.relays != [ ]) {
      relays = map (lib.filterAttrs (_: value: value != null)) cfg.relays;
    }
    // optionalAttrs cfg.portMapping { portMapping = true; }
    // optionalAttrs cfg.coordinator { coordinator = true; }
    // optionalAttrs (cfg.advertiseAddress != null) { inherit (cfg) advertiseAddress; }
    // optionalAttrs (cfg.authorizedKeys != [ ]) {
      authorizedKeysFile = toString (
        pkgs.writeText "axome-authorized-keys" (lib.concatMapStrings (key: "${key}\n") cfg.authorizedKeys)
      );
    };
}
