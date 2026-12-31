{
  lib,
  pkgs,
  b2n,
  rust,
  runtimeLibraries,
}:
let
  # Workspace crates compile incrementally; every other crate goes through sccache.
  # sccache cannot cache an incremental crate and refuses to start while CARGO_INCREMENTAL is
  # set, so those calls go straight to rustc. The file is named `sccache` because the `cc`
  # crate caches C objects only through a wrapper of that name.
  rustcWrapper = pkgs.writeShellScriptBin "sccache" ''
    for arg; do
      case $arg in incremental=* | -Cincremental=*) exec "$@" ;; esac
    done
    unset CARGO_INCREMENTAL
    exec ${pkgs.sccache}/bin/sccache "$@"
  '';
in
pkgs.mkShell {
  name = "axome-dev-shell";

  nativeBuildInputs = [
    pkgs.clang
    pkgs.pkg-config
  ];

  buildInputs = runtimeLibraries ++ [
    pkgs.aws-lc
    pkgs.sqlite
    pkgs.zstd
  ];

  packages = [
    b2n
    pkgs.bun
    rust
    pkgs.cargo-nextest
    pkgs.curl
    pkgs.file
    pkgs.forgejo-mcp
    pkgs.git
    pkgs.fish
    pkgs.fish-lsp
    pkgs.gsettings-desktop-schemas
    pkgs.go
    pkgs.gopls
    pkgs.jq
    pkgs.biome
    pkgs.mold
    pkgs.nixfmt
    pkgs.nil
    pkgs.pyright
    pkgs.ripgrep
    pkgs.sccache
    pkgs.shared-mime-info
    pkgs.svelte-language-server
    pkgs.tailwindcss-language-server
    pkgs.vtsls
    pkgs.vscode-langservers-extracted
    pkgs.wget
  ];

  shellHook = ''
    # Record pre-devshell values so a dev Axome restores them for the processes it launches.
    axome_export() {
      local original="AXOME_ORIG_$1"
      [ -n "''${!original+x}" ] || export "$original=''${!1-__AXOME_UNSET__}"
      export "$1=$2"
    }
    # aws-lc-sys detects pkg-config automatically; the other two require opt-in.
    axome_export LIBSQLITE3_SYS_USE_PKG_CONFIG "1"
    axome_export ZSTD_SYS_USE_PKG_CONFIG "1"
    axome_export RUST_SRC_PATH "${rust}/lib/rustlib/src/rust/library"
    # Nightly can type-check large crates in parallel (-Zthreads).
    axome_export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER "clang"
    axome_export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS "-C link-arg=-fuse-ld=mold -Zthreads=6"
    axome_export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER "clang"
    axome_export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUSTFLAGS "-C link-arg=-fuse-ld=mold -Zthreads=6"
    axome_export RUSTC_WRAPPER "${rustcWrapper}/bin/sccache"
    axome_export CARGO_INCREMENTAL "1"
    # `@tauri-apps/cli` 2.13+ links `liblzma.so.5` (`pkgs.xz`) dynamically.
    axome_export LD_LIBRARY_PATH "${lib.makeLibraryPath (runtimeLibraries ++ [ pkgs.xz ])}"
    axome_export LIBCLANG_PATH "${pkgs.llvmPackages.libclang.lib}/lib"
    # Keep EGL, DRI, and GBM on this Mesa; host drivers may need a newer glibc.
    axome_export __EGL_VENDOR_LIBRARY_FILENAMES "${pkgs.mesa}/share/glvnd/egl_vendor.d/50_mesa.json"
    axome_export LIBGL_DRIVERS_PATH "${pkgs.mesa}/lib/dri"
    axome_export GBM_BACKENDS_PATH "${pkgs.mesa}/lib/gbm"
    axome_export GIO_MODULE_DIR "${pkgs.glib-networking}/lib/gio/modules"
    axome_export XDG_DATA_DIRS "${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}:${pkgs.shared-mime-info}/share''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
    axome_export BUN_INSTALL "$PWD/.bun"
    unset -f axome_export
    git config --local core.hooksPath .githooks
  '';
}
