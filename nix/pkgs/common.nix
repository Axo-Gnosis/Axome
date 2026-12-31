{ lib }:
{
  # Runtime libraries needed by WebKitGTK/Tauri at both build and run time.
  runtimeLibsFor =
    pkgs: with pkgs; [
      atk
      cairo
      dbus
      gdk-pixbuf
      glib
      glib-networking
      gtk3
      librsvg
      libsoup_3
      pango
      webkitgtk_4_1
    ];

  # Filter for crane workspace sources: keep Rust source, Tauri configs, desktop files, migrations, icons, and integrations.
  workspaceSourceFilter =
    craneLib: path: type:
    (craneLib.filterCargoSources path type)
    || (lib.hasSuffix "tauri.conf.json" path)
    || (lib.hasSuffix "tauri.dev.conf.json" path)
    || (lib.hasSuffix "axome.desktop" path)
    || (lib.hasInfix "src-crates/axome-core/integrations" path)
    # bundled.rs embeds these Markdown definitions with include_str! in all binaries.
    || (lib.hasInfix "/src-crates/axome-core/src/services/axo/bundled/" path)
    # browser_kit.rs embeds the canonical browser kit CSS/JS with include_str!.
    || (lib.hasInfix "/src/lib/assets/browser-kit/" path)
    || (lib.hasInfix "src-tauri/capabilities" path)
    || (lib.hasInfix "src-tauri/icons" path)
    || (lib.hasInfix "src-crates/axome-core/migrations" path);
}
