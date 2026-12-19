{
  lib,
  pkgs,
  craneLib,
  version,
  workspaceSourceFilter,
  src,
  webFrontend,
}:
let
  serverArgs = {
    pname = "axome-server";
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
    cargoExtraArgs = "--locked -p axome-server";
    cargoTestExtraArgs = "-p axome-server";
    PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD = "1";
  };

  serverCargoArtifacts = craneLib.buildDepsOnly (
    (builtins.removeAttrs serverArgs [
      "version"
      "nativeCheckInputs"
      "preCheck"
      "cargoTestExtraArgs"
    ])
    // {
      version =
        (builtins.fromTOML (builtins.readFile (src + "/src-crates/axome-server/Cargo.toml")))
        .package.version;
    }
  );
  unwrapped = craneLib.buildPackage (
    serverArgs
    // {
      cargoArtifacts = serverCargoArtifacts;
    }
  );
in
pkgs.runCommand "axome-server-${version}"
  {
    nativeBuildInputs = [ pkgs.makeWrapper ];
    meta = {
      description = "Axome service for local and remote workspaces";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome-server";
    };
  }
  ''
    makeWrapper "${unwrapped}/bin/axome-server" "$out/bin/axome-server" \
      --set-default PLAYWRIGHT_NODE_EXE "${lib.getExe pkgs.nodejs}" \
      --set-default PLAYWRIGHT_CLI_JS "${pkgs.playwright-driver}/cli.js" \
      --add-flags "--web-assets-dir ${webFrontend} --bun ${pkgs.bun}/bin/bun"
    mkdir -p "$out/lib/systemd/user"
    substitute ${src + "/packaging/axome-server.service"} "$out/lib/systemd/user/axome-server.service" \
      --replace-fail /usr/bin/axome-server "$out/bin/axome-server"
  ''
