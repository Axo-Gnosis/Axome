{
  lib,
  pkgs,
  craneLib,
  frontend,
  version,
  runtimeLibraries,
  workspaceSourceFilter,
  src,
}:
let
  desktopFile = src + "/src-tauri/axome.desktop";

  commonArgs = {
    pname = "axome";
    inherit version;
    src = lib.cleanSourceWith {
      inherit src;
      filter = workspaceSourceFilter craneLib;
    };

    doCheck = false;
    strictDeps = true;

    nativeBuildInputs = with pkgs; [
      clang
      pkg-config
      wrapGAppsHook3
      # --run needs a shell wrapper; wrapGAppsHook3 may bring the binary one.
      makeShellWrapper
    ];

    buildInputs = runtimeLibraries;

    # cargo test spawns `git` from services::git tests; sandbox PATH
    # is empty otherwise. Scoped to checkPhase to keep dep cache lean.
    nativeCheckInputs = [ pkgs.git ];

    # Tauri's mock windows still create their app-local data directory.
    preCheck = ''
      export HOME="$TMPDIR"
      export XDG_DATA_HOME="$TMPDIR/.local/share"
    '';

    # The tauri CLI injects this feature automatically; raw cargo does not.
    # Without it, cfg(dev) stays active and assets are not embedded.
    cargoExtraArgs = "--locked -p axome --features tauri/custom-protocol";
    cargoTestExtraArgs = "-p axome-browser -p axome-cli -p axome-core -p axome-protocol -p axome-remote -p axome-server -p axome --features tauri/custom-protocol";

    PLAYWRIGHT_SKIP_DRIVER_DOWNLOAD = "1";
    LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";
    TAURI_CONFIG = builtins.toJSON { inherit version; };
  };

  cargoArtifacts = craneLib.buildDepsOnly (
    (builtins.removeAttrs commonArgs [
      "version"
      "TAURI_CONFIG"
    ])
    // {
      version = (builtins.fromTOML (builtins.readFile (src + "/src-tauri/Cargo.toml"))).package.version;
      preBuild = ''
        mkdir -p build
        echo '<html></html>' > build/index.html
      '';
    }
  );
in
craneLib.buildPackage (
  commonArgs
  // {
    inherit cargoArtifacts;

    preBuild = ''
      mkdir -p build
      cp -r ${frontend}/* build/
    '';

    postInstall = ''
      install -Dm644 src-tauri/icons/128x128.png $out/share/icons/hicolor/128x128/apps/axome.png
      install -Dm644 ${desktopFile} $out/share/applications/axome.desktop
      mkdir -p "$out/lib/axome"
      ln -s "${pkgs.bun}/bin/bun" "$out/lib/axome/bun"
    '';

    dontWrapGApps = true;
    # Record each variable's pre-wrapper value first so Axome can undo the
    # wrapper for the processes it launches (see services/env.rs).
    postFixup = ''
      recordOriginals=()
      for name in $(printf '%s\n' "''${gappsWrapperArgs[@]}" \
          | awk 'take { print; take = 0 } /^--(prefix|suffix|set|set-default|unset|prefix-each|suffix-each|prefix-contents|suffix-contents)$/ { take = 1 }' \
          | sort -u); do
        recordOriginals+=(--run "export AXOME_ORIG_$name=\"\''${$name-__AXOME_UNSET__}\"")
      done
      wrapProgramShell $out/bin/axome \
        "''${recordOriginals[@]}" \
        "''${gappsWrapperArgs[@]}" \
        --set-default PLAYWRIGHT_NODE_EXE "${lib.getExe pkgs.nodejs}" \
        --set-default PLAYWRIGHT_CLI_JS "${pkgs.playwright-driver}/cli.js"
    '';

    meta = {
      description = "Axome - Linux-first desktop app for coding-agent CLIs";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome";
    };
  }
)
