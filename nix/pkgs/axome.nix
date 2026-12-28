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
    ];

    buildInputs = runtimeLibraries;

    # The tauri CLI injects this feature automatically; raw cargo does not.
    # Without it, cfg(dev) stays active and assets are not embedded.
    cargoExtraArgs = "--locked -p axome --features tauri/custom-protocol";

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
      for icon in src-tauri/icons/*x*.png; do
        size="$(basename "$icon" .png)"
        case "$size" in *@*) continue ;; esac
        install -Dm644 "$icon" "$out/share/icons/hicolor/$size/apps/axome.png"
      done
      install -Dm644 src-tauri/icons/icon.svg "$out/share/icons/hicolor/scalable/apps/axome.svg"
      install -Dm644 src-tauri/icons/axome-symbolic.svg "$out/share/icons/hicolor/scalable/apps/axome-symbolic.svg"
      install -Dm644 ${desktopFile} $out/share/applications/axome.desktop
    '';

    meta = {
      description = "Axome - Linux-first desktop app for coding-agent CLIs";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
      mainProgram = "axome";
    };
  }
)
