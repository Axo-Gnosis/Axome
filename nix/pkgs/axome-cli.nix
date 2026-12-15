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
    # axome-browser's playwright-rs pulls native-tls/openssl-sys; rquickjs-sys compiles QuickJS C sources.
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
    PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD = "1";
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

  # Keep lib/axome/bun inside unwrapped so the outer package exposes only bin/axome-cli
  # and cannot collide with desktop axome in home.packages or systemPackages.
  unwrapped = craneLib.buildPackage (
    cliArgs
    // {
      cargoArtifacts = cliCargoArtifacts;
      postInstall = ''
        mkdir -p "$out/lib/axome"
        ln -s "${pkgs.bun}/bin/bun" "$out/lib/axome/bun"
      '';
    }
  );
in
pkgs.runCommand "axome-cli-${version}"
  {
    passthru = { inherit unwrapped; };
    meta = {
      description = "Proof-of-concept fullscreen terminal client and CLI for Axome";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome-cli";
    };
  }
  ''
    mkdir -p "$out/bin"
    cat > "$out/bin/axome-cli" <<'EOF'
    #!${pkgs.runtimeShell}
    export PLAYWRIGHT_NODE_EXE="''${PLAYWRIGHT_NODE_EXE:-${lib.getExe pkgs.nodejs}}"
    export PLAYWRIGHT_CLI_JS="''${PLAYWRIGHT_CLI_JS:-${pkgs.playwright-driver}/cli.js}"
    exec "${unwrapped}/bin/axome-cli" "$@"
    EOF
    chmod +x "$out/bin/axome-cli"
  ''
