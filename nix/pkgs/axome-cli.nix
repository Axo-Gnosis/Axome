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
    buildInputs = [ pkgs.openssl ];
    doCheck = false;
    nativeCheckInputs = [ pkgs.git ];
    preCheck = ''
      export HOME="$TMPDIR"
      export XDG_DATA_HOME="$TMPDIR/.local/share"
    '';
    cargoExtraArgs = "--locked -p axome-cli";
    cargoTestExtraArgs = "-p axome-cli";
  };

  cliCargoArtifacts = craneLib.buildDepsOnly (
    (builtins.removeAttrs cliArgs [
      "version"
      "nativeCheckInputs"
      "preCheck"
      "cargoTestExtraArgs"
    ])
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
