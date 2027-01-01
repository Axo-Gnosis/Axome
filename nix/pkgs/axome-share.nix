{
  lib,
  craneLib,
  version,
  workspaceSourceFilter,
  src,
}:
let
  shareArgs = {
    pname = "axome-share";
    inherit version;
    src = lib.cleanSourceWith {
      inherit src;
      filter = workspaceSourceFilter craneLib;
    };
    strictDeps = true;
    doCheck = false;
    cargoExtraArgs = "--locked -p axome-share";
  };

  shareCargoArtifacts = craneLib.buildDepsOnly (
    shareArgs
    // {
      version =
        (builtins.fromTOML (builtins.readFile (src + "/src-crates/axome-share/Cargo.toml")))
        .package.version;
    }
  );
in
craneLib.buildPackage (
  shareArgs
  // {
    cargoArtifacts = shareCargoArtifacts;
    meta = {
      description = "Standalone, unprivileged Axome artifact hosting daemon";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome-share";
    };
  }
)
