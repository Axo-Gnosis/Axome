{
  lib,
  pkgs,
  axome-cli,
  version,
  src,
  maintainer ? "Chris Toph <toph@ryot.foo>",
  homepage ? "https://github.com/TophC7/Axome",
}:
let
  cleanVersion = builtins.replaceStrings [ "-" ] [ "." ] version;
  debArch =
    {
      "x86_64-linux" = "amd64";
      "aarch64-linux" = "arm64";
    }
    .${pkgs.stdenv.hostPlatform.system}
      or (throw "Unsupported architecture for deb: ${pkgs.stdenv.hostPlatform.system}");

  rpmArch =
    {
      "x86_64-linux" = "x86_64";
      "aarch64-linux" = "aarch64";
    }
    .${pkgs.stdenv.hostPlatform.system}
      or (throw "Unsupported architecture for rpm: ${pkgs.stdenv.hostPlatform.system}");

  tarArch =
    {
      "x86_64-linux" = "x86_64";
      "aarch64-linux" = "aarch64";
    }
    .${pkgs.stdenv.hostPlatform.system}
      or (throw "Unsupported architecture for tarball: ${pkgs.stdenv.hostPlatform.system}");

  interpreter =
    {
      "x86_64-linux" = "/lib64/ld-linux-x86-64.so.2";
      "aarch64-linux" = "/lib/ld-linux-aarch64.so.1";
    }
    .${pkgs.stdenv.hostPlatform.system};

  tarBaseName = "axome-cli-${cleanVersion}-linux-${tarArch}";

  # Reusable relocatable bundle containing binary, libraries, bundled Bun, and launcher.
  bundle = pkgs.stdenv.mkDerivation {
    pname = "axome-cli-bundle";
    version = cleanVersion;

    nativeBuildInputs = [ pkgs.patchelf ];
    dontUnpack = true;
    # The launcher runs on foreign hosts; keep `#!/bin/sh` instead of a Nix store shell.
    dontPatchShebangs = true;

    buildPhase = ''
            runHook preBuild

            mkdir -p "$out/bin" "$out/lib" "$out/share/doc/axome-cli"

            # 1. Stripped raw binary and bundled Bun
            cp "${axome-cli.unwrapped}/bin/axome-cli" "$out/bin/.axome-cli-bin"
            chmod +w "$out/bin/.axome-cli-bin"
            ${pkgs.stdenv.cc.targetPrefix}strip "$out/bin/.axome-cli-bin"
            patchelf --set-rpath '$ORIGIN/../lib' "$out/bin/.axome-cli-bin"
            install -Dm755 "${pkgs.bun}/bin/bun" "$out/lib/axome/bun"
            patchelf --set-interpreter ${interpreter} --remove-rpath "$out/lib/axome/bun"

            # 2. Gather dynamic runtime libraries (glibc and libgcc)
            for lib in $(patchelf --print-needed "$out/bin/.axome-cli-bin"); do
              found=$(find "${pkgs.glibc}/lib" "${pkgs.stdenv.cc.cc.lib}/lib" -maxdepth 1 -name "$lib" | head -n 1)
              if [ -n "$found" ]; then
                cp -L "$found" "$out/lib/"
              fi
            done
            find "${pkgs.glibc}/lib" -maxdepth 1 -name 'ld-linux*' -exec cp -L {} "$out/lib/" \;
            ldSoName="$(basename "$(find "$out/lib" -maxdepth 1 -name 'ld-linux*' | head -n 1)")"

            # 3. Wrapper script for relocatable standalone execution.
            # Because ld.so lives under $BASE_DIR/lib, current_exe() resolves ../lib/axome/bun
            # to $BASE_DIR/lib/axome/bun without injecting a --bun flag into argv.
            cat > "$out/bin/axome-cli" <<EOF
      #!/bin/sh
      set -e
      BIN_DIR="\$(cd "\$(dirname "\$0")" && pwd)"
      BASE_DIR="\$(cd "\$BIN_DIR/.." && pwd)"
      LIB_DIR="\$BASE_DIR/lib"
      exec "\$LIB_DIR/$ldSoName" --inhibit-cache --library-path "\$LIB_DIR" --argv0 axome-cli "\$BIN_DIR/.axome-cli-bin" "\$@"
      EOF
            chmod +x "$out/bin/axome-cli"

            # 4. License
            install -Dm644 "${src}/LICENSE" "$out/share/doc/axome-cli/LICENSE"

            runHook postBuild
    '';

    meta = {
      description = "Self-contained relocatable bundle for Axome CLI";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
    };
  };

  deb = pkgs.stdenv.mkDerivation {
    pname = "axome-cli-deb";
    inherit version;
    nativeBuildInputs = [ pkgs.dpkg ];
    dontUnpack = true;

    buildPhase = ''
            runHook preBuild

            pkgdir="$TMPDIR/pkg"
            mkdir -p "$pkgdir/DEBIAN" "$pkgdir/usr/bin" "$pkgdir/usr/lib/axome-cli/bin" "$pkgdir/usr/lib/axome-cli/lib" "$pkgdir/usr/share/doc/axome-cli"

            cat > "$pkgdir/DEBIAN/control" <<EOF
      Package: axome-cli
      Version: ${cleanVersion}
      Section: devel
      Priority: optional
      Architecture: ${debArch}
      Maintainer: ${maintainer}
      Homepage: ${homepage}
      Depends: git
      Description: Proof-of-concept fullscreen terminal client and CLI for Axome
       Axome CLI is a terminal client and one-shot CLI for Axo and Axome.
      EOF

            cp -r "${bundle}/bin/." "$pkgdir/usr/lib/axome-cli/bin/"
            cp -r "${bundle}/lib/." "$pkgdir/usr/lib/axome-cli/lib/"

            cat > "$pkgdir/usr/bin/axome-cli" <<'EOF'
      #!/bin/sh
      exec /usr/lib/axome-cli/bin/axome-cli "$@"
      EOF
            chmod +x "$pkgdir/usr/bin/axome-cli"
            cp "${bundle}/share/doc/axome-cli/LICENSE" "$pkgdir/usr/share/doc/axome-cli/"

            mkdir -p "$out"
            dpkg-deb --build --root-owner-group --threads-max=0 -Zzstd "$pkgdir" "$out/axome-cli_${cleanVersion}_${debArch}.deb"

            runHook postBuild
    '';

    meta = {
      description = "Self-contained Debian package for Axome CLI";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
    };
  };

  rpm = pkgs.stdenv.mkDerivation {
    pname = "axome-cli-rpm";
    inherit version;
    nativeBuildInputs = [ pkgs.rpm ];
    dontUnpack = true;

    buildPhase = ''
            runHook preBuild

            topdir="$TMPDIR/rpmbuild"
            mkdir -p "$topdir"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS,rpmdb}
            pkgdir="$topdir/pkg"
            mkdir -p "$pkgdir/usr/bin" "$pkgdir/usr/lib/axome-cli/bin" "$pkgdir/usr/lib/axome-cli/lib" "$pkgdir/usr/share/doc/axome-cli"

            cp -r "${bundle}/bin/." "$pkgdir/usr/lib/axome-cli/bin/"
            cp -r "${bundle}/lib/." "$pkgdir/usr/lib/axome-cli/lib/"

            cat > "$pkgdir/usr/bin/axome-cli" <<'EOF'
      #!/bin/sh
      exec /usr/lib/axome-cli/bin/axome-cli "$@"
      EOF
            chmod +x "$pkgdir/usr/bin/axome-cli"
            cp "${bundle}/share/doc/axome-cli/LICENSE" "$pkgdir/usr/share/doc/axome-cli/"

            cat > "$topdir/SPECS/axome-cli.spec" <<EOF
      %define _binary_payload w3T.zstdio
      %define __strip /bin/true
      %define __brp_strip /bin/true
      %define __brp_ldconfig /bin/true
      %define _build_id_links none
      AutoReqProv: no

      Name: axome-cli
      Version: ${cleanVersion}
      Release: 1
      Summary: Proof-of-concept fullscreen terminal client and CLI for Axome
      License: AGPL-3.0-or-later
      URL: ${homepage}
      Packager: ${maintainer}
      Requires: git

      %description
      Axome CLI is a terminal client and one-shot CLI for Axo and Axome.

      %files
      %defattr(-,root,root,-)
      /usr/bin/axome-cli
      /usr/lib/axome-cli
      /usr/share/doc/axome-cli/LICENSE
      EOF

            # RPM defaults to /var/tmp, which is not writable in the Nix sandbox.
            rpmbuild -bb \
              --target "${rpmArch}" \
              --define "_topdir $topdir" \
              --define "_tmppath $TMPDIR" \
              --define "_dbpath $topdir/rpmdb" \
              --buildroot "$pkgdir" \
              "$topdir/SPECS/axome-cli.spec"

            mkdir -p "$out"
            cp "$topdir"/RPMS/*/*.rpm "$out/"

            runHook postBuild
    '';

    meta = {
      description = "Self-contained RPM package for Axome CLI";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
    };
  };

  tarball = pkgs.stdenv.mkDerivation {
    pname = "axome-cli-tarball";
    inherit version;
    dontUnpack = true;

    buildPhase = ''
            runHook preBuild

            workdir="$TMPDIR/${tarBaseName}"
            mkdir -p "$workdir"
            cp -r "${bundle}/"* "$workdir/"
            ln -s share/doc/axome-cli/LICENSE "$workdir/LICENSE"

            cat > "$workdir/install.sh" <<'EOF'
      #!/bin/sh
      set -e
      PREFIX="''${PREFIX:-/usr/local}"
      echo "Installing axome-cli to $PREFIX..."

      SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
      BIN_DIR="$PREFIX/bin"
      LIB_DIR="$PREFIX/lib/axome-cli"

      mkdir -p "$BIN_DIR" "$LIB_DIR/bin" "$LIB_DIR/lib"
      cp -r "$SCRIPT_DIR/bin/." "$LIB_DIR/bin/"
      cp -r "$SCRIPT_DIR/lib/." "$LIB_DIR/lib/"

      cat > "$BIN_DIR/axome-cli" <<INNER
      #!/bin/sh
      exec "$LIB_DIR/bin/axome-cli" "\$@"
      INNER
      chmod +x "$BIN_DIR/axome-cli"

      echo "Successfully installed axome-cli to $BIN_DIR/axome-cli"
      EOF
            chmod +x "$workdir/install.sh"

            mkdir -p "$out"
            tar -czf "$out/${tarBaseName}.tar.gz" -C "$TMPDIR" "${tarBaseName}"

            runHook postBuild
    '';

    meta = {
      description = "Standalone portable tarball for Axome CLI";
      license = lib.licenses.agpl3Plus;
      platforms = lib.platforms.linux;
    };
  };
in
{
  inherit
    bundle
    deb
    rpm
    tarball
    ;
}
