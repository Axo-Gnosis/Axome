{
  description = "Axome - Linux-first Agentic Development Environment";

  nixConfig = {
    extra-substituters = [
      "https://cache.nixos.org"
      "https://nix-community.cachix.org"
    ];
    extra-trusted-public-keys = [
      "cache.nixos.org-1:6NCHdD59X431o0gWypbMrAURkbJ16ZPMQFGspcDShjY="
      "nix-community.cachix.org-1:mB9FSh9qf2dCimDSUo8Zy7bkq5CX+/rkCWyvRCYg3Fs="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

    crane.url = "github:ipetkov/crane";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };

    bun2nix = {
      url = "github:nix-community/bun2nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      crane,
      rust-overlay,
      bun2nix,
    }:
    let
      lib = nixpkgs.lib;
      envVersion = builtins.getEnv "APP_VERSION";
      revision = self.shortRev or self.dirtyShortRev or "dev";
      version = if envVersion != "" then envVersion else "0.0.0+${revision}";
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = lib.genAttrs systems;
      pkgsFor = system: import nixpkgs { inherit system; };
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          b2n = bun2nix.packages.${system}.default;
          # These packages consume compiled artifacts only. Crane's preliminary
          # cargo check caches a second set of metadata no build here uses.
          stable = (rust-overlay.lib.mkRustBin { } pkgs).stable."1.100.1".minimal;
          craneLib = ((crane.mkLib pkgs).overrideToolchain stable).overrideScope (
            _: prev: {
              buildDepsOnly =
                args:
                prev.buildDepsOnly (
                  args
                  // {
                    buildPhaseCargoCommand = "cargoWithProfile build ${args.cargoExtraArgs}";
                  }
                );
            }
          );
          common = import ./nix/pkgs/common.nix { inherit lib; };
          runtimeLibraries = common.runtimeLibsFor pkgs;

          frontend = pkgs.callPackage ./nix/pkgs/frontend.nix {
            inherit b2n;
            src = ./.;
          };

          webFrontend = pkgs.callPackage ./nix/pkgs/frontend.nix {
            inherit b2n;
            src = ./.;
            target = "web";
          };

          axome-desktop-unwrapped = pkgs.callPackage ./nix/pkgs/axome.nix {
            inherit
              craneLib
              frontend
              version
              runtimeLibraries
              ;
            workspaceSourceFilter = common.workspaceSourceFilter;
            src = ./.;
          };

          axome-server = pkgs.callPackage ./nix/pkgs/axome-server.nix {
            inherit craneLib version webFrontend;
            workspaceSourceFilter = common.workspaceSourceFilter;
            src = ./.;
          };

          axome = pkgs.symlinkJoin {
            pname = "axome";
            inherit version;
            inherit (axome-desktop-unwrapped) meta;
            paths = [
              axome-desktop-unwrapped
              axome-server
            ];
            # The unit's tray launches this package's desktop app. A hand-run
            # `axome-server serve` finds the same `axome` on PATH.
            postBuild = ''
              unit=lib/systemd/user/axome-server.service
              rm "$out/$unit"
              substitute "${axome-server}/$unit" "$out/$unit" \
                --replace-fail "bin/axome-server serve" "bin/axome-server serve --desktop ${axome-desktop-unwrapped}/bin/axome"
            '';
          };

          axome-cli = pkgs.callPackage ./nix/pkgs/axome-cli.nix {
            inherit craneLib version;
            workspaceSourceFilter = common.workspaceSourceFilter;
            src = ./.;
          };

          axome-share = pkgs.callPackage ./nix/pkgs/axome-share.nix {
            inherit craneLib version;
            inherit (common) workspaceSourceFilter;
            src = ./.;
          };

        in
        {
          inherit
            frontend
            axome
            axome-desktop-unwrapped
            axome-server
            axome-share
            axome-cli
            ;
          frontend-web = webFrontend;
          default = axome;
        }
      );

      nixosModules = rec {
        axome-server = {
          key = "axome#nixosModules.axome-server";
          imports = [ (import ./nix/modules/axome-server.nix { inherit self; }) ];
        };
        axome-share = {
          key = "axome#nixosModules.axome-share";
          imports = [ (import ./nix/modules/axome-share.nix { inherit self; }) ];
        };
        default = {
          key = "axome#nixosModules.default";
          imports = [
            axome-server
            axome-share
          ];
        };
      };
      homeManagerModules = rec {
        # Keyed so a configuration importing it from several places (desktop and server) gets it once.
        axome = {
          key = "axome#homeManagerModules.axome";
          imports = [ (import ./nix/modules/axome-home.nix { inherit self; }) ];
        };
        default = axome;
      };

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
          b2n = bun2nix.packages.${system}.default;
          common = import ./nix/pkgs/common.nix { inherit lib; };
          runtimeLibraries = common.runtimeLibsFor pkgs;
        in
        {
          default = pkgs.callPackage ./nix/devshell.nix {
            inherit b2n runtimeLibraries;
            rust = (rust-overlay.lib.mkRustBin { } pkgs).nightly."2026-12-18".minimal.override {
              extensions = [
                "clippy"
                "rustfmt"
                "rust-src"
                "rust-analyzer"
              ];
            };
          };
        }
      );

      formatter = forAllSystems (system: (pkgsFor system).nixfmt);
    };
}
