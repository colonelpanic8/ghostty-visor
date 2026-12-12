{
  description = "Minimal Ghostty-powered dropdown visor with a color-coded Tailscale/SSH host sidebar";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-utils.url = "github:numtide/flake-utils";
    ghostty-src = {
      url = "github:bvolpato/ghostty/600b904c8e29d6df0f7a4f1d2263166b2f6fb8a5";
      flake = false;
    };
  };

  outputs = {
    self,
    nixpkgs,
    fenix,
    flake-utils,
    ghostty-src,
  }:
    flake-utils.lib.eachDefaultSystem (
      system: let
        pkgs = nixpkgs.legacyPackages.${system};
        lib = pkgs.lib;
        fenixPkgs = fenix.packages.${system};
        toolchain = fenixPkgs.stable.withComponents [
          "cargo"
          "clippy"
          "rust-src"
          "rustc"
          "rustfmt"
          "rust-analyzer"
        ];
        rustPlatform = pkgs.makeRustPlatform {
          cargo = toolchain;
          rustc = toolchain;
        };
        cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        version = cargoToml.workspace.package.version;

        ghosttyBaseDeps = pkgs.callPackage "${ghostty-src}/build.zig.zon.nix" {
          name = "ghostty-visor-zig-deps-base";
        };
        itijahDep = pkgs.fetchzip {
          url = "https://github.com/manaflow-ai/itijah/archive/48572f235d2005b9bfb88c622ce8268f15c7c491.tar.gz";
          hash = "sha256-8qw6sxDHZftndqKpnBhHJloCfUQXk5hJ8ZQ4sa44EXs=";
        };
        ucdDep = pkgs.fetchzip {
          url = "https://www.unicode.org/Public/zipped/16.0.0/UCD.zip";
          stripRoot = false;
          hash = "sha256-GgEYjOLrxxfTAQsc2bpi7ShoAr3up8z7GXXpe+txFuw=";
        };
        ghosttyDeps = pkgs.runCommand "ghostty-visor-zig-deps" {} ''
          mkdir -p "$out"
          for entry in "${ghosttyBaseDeps}"/*; do
            ln -s "$entry" "$out/$(basename "$entry")"
          done
          ln -s "${itijahDep}" "$out/itijah-0.2.1-keFZYUG4AwDBukws7ED5UquPdSOnzvHuvMnJWQdnycQ5"
          ln -s "${ucdDep}" "$out/N-V-__8AALTJcQJ3hosujokSgxYTsa3q1mDZ2dasYhuJwaOV"
        '';

        libghostty-internal = pkgs.stdenv.mkDerivation {
          pname = "libghostty-internal";
          version = "1.3.2-dev-limux";
          src = ghostty-src;

          strictDeps = true;

          nativeBuildInputs = [
            pkgs.gettext
            pkgs.ncurses
            pkgs.pkg-config
            pkgs.zig_0_16
          ];

          buildInputs = [
            pkgs.bzip2
            pkgs.expat
            pkgs.fontconfig
            pkgs.freetype
            pkgs.glslang
            pkgs.harfbuzz
            pkgs.libGL
            pkgs.libepoxy
            pkgs.libpng
            pkgs.libxkbcommon
            pkgs.libxml2
            pkgs.oniguruma
            pkgs.simdutf
            pkgs.spirv-cross
            pkgs.wayland
            pkgs.zlib
          ];

          dontSetZigDefaultFlags = true;
          dontConfigure = true;

          buildPhase = ''
            runHook preBuild
            export HOME="$TMPDIR"
            export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-cache"
            zig build \
              --system "${ghosttyDeps}" \
              -Dapp-runtime=none \
              -Doptimize=ReleaseFast \
              -Dcpu=baseline \
              -Demit-docs=false \
              -fno-sys=gtk4-layer-shell \
              --prefix "$out"
            runHook postBuild
          '';

          installPhase = ''
            runHook preInstall
            test -f "$out/lib/libghostty-internal.so"
            mkdir -p "$out/share/ghostty-visor-glad"
            cp -r vendor/glad/src vendor/glad/include "$out/share/ghostty-visor-glad/"
            runHook postInstall
          '';
        };

        guiBuildInputs = [
          pkgs.gtk4
          pkgs.libadwaita
          pkgs.libepoxy
          pkgs.libGL
          pkgs.wayland
          pkgs.libxkbcommon
          pkgs.fontconfig
          pkgs.freetype
          pkgs.harfbuzz
          pkgs.oniguruma
          pkgs.glslang
          pkgs.bzip2
          pkgs.zlib
          libghostty-internal
        ];

        ghostty-visor = rustPlatform.buildRustPackage {
          pname = "ghostty-visor";
          inherit version;
          src = lib.cleanSource ./.;

          cargoLock = {
            lockFile = ./Cargo.lock;
          };

          nativeBuildInputs = [
            pkgs.pkg-config
            pkgs.wrapGAppsHook4
          ];

          buildInputs = guiBuildInputs;

          env = {
            GHOSTTY_LIB_DIR = "${libghostty-internal}/lib";
            GHOSTTY_GLAD_DIR = "${libghostty-internal}/share/ghostty-visor-glad";
          };

          preFixup = ''
            gappsWrapperArgs+=(
              --set-default GHOSTTY_RESOURCES_DIR "${libghostty-internal}/share/ghostty"
              --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath [pkgs.libGL pkgs.libepoxy]}"
              --prefix PATH : "${lib.makeBinPath [pkgs.openssh pkgs.tailscale pkgs.coreutils pkgs.gnused]}"
            )
          '';

          meta = {
            description = "Minimal Ghostty-powered visor with a color-coded Tailscale/SSH host sidebar";
            license = lib.licenses.mit;
            mainProgram = "ghostty-visor";
            platforms = lib.platforms.linux;
          };
        };
      in {
        packages = {
          default = ghostty-visor;
          inherit ghostty-visor libghostty-internal;
        };

        apps.default = {
          type = "app";
          program = "${ghostty-visor}/bin/ghostty-visor";
        };

        devShells.default = pkgs.mkShell {
          nativeBuildInputs = [
            toolchain
            pkgs.pkg-config
            pkgs.just
            pkgs.alejandra
            pkgs.zig_0_16
          ];
          buildInputs = guiBuildInputs;

          GHOSTTY_LIB_DIR = "${libghostty-internal}/lib";
          GHOSTTY_GLAD_DIR = "${libghostty-internal}/share/ghostty-visor-glad";
          GHOSTTY_RESOURCES_DIR = "${libghostty-internal}/share/ghostty";
          LD_LIBRARY_PATH = lib.makeLibraryPath [
            libghostty-internal
            pkgs.libepoxy
            pkgs.libGL
          ];
        };

        formatter = pkgs.alejandra;
      }
    );
}
