{
  lib,
  pkgs,
  craneLib,
  version,
  workspaceSourceFilter,
  src,
}:
let
  cliArgs = {
    pname = "axome-cli";
    inherit version;
    src = lib.cleanSourceWith {
      inherit src;
      filter = workspaceSourceFilter craneLib;
    };
    strictDeps = true;
    nativeBuildInputs = with pkgs; [
      clang
      pkg-config
    ];
    doCheck = false;
    cargoExtraArgs = "--locked -p axome-cli";
  };

  cliCargoArtifacts = craneLib.buildDepsOnly (
    cliArgs
    // {
      version =
        (builtins.fromTOML (builtins.readFile (src + "/src-crates/axome-cli/Cargo.toml"))).package.version;
    }
  );
in
craneLib.buildPackage (
  cliArgs
  // {
    cargoArtifacts = cliCargoArtifacts;
    meta = {
      description = "Fullscreen terminal client and one-shot CLI for Axome";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome-cli";
    };
  }
)
