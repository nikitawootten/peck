{
  description = "peck: Vimium-style mouseless navigation for Niri and Umbriel";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs = { nixpkgs, rust-overlay, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f:
        nixpkgs.lib.genAttrs systems
          (system: f { inherit system; pkgs = import nixpkgs { inherit system; overlays = [ rust-overlay.overlays.default ]; }; });

      toolchain = pkgs: pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
      rustPlatform = pkgs: pkgs.makeRustPlatform {
        cargo = toolchain pkgs;
        rustc = toolchain pkgs;
      };
      nativeBuildInputs = pkgs: [ pkgs.pkg-config ];
      buildInputs = pkgs: [
        pkgs.fontconfig
        pkgs.freetype
        pkgs.libxkbcommon
        pkgs.wayland
      ];
      runtimeLibraries = pkgs: [
        pkgs.libGL
        pkgs.vulkan-loader
        pkgs.wayland
      ];

      peckFor = pkgs: (rustPlatform pkgs).buildRustPackage {
        pname = "peck";
        version = "0.1.0";
        src = pkgs.lib.fileset.toSource {
          root = ./.;
          fileset = pkgs.lib.fileset.unions [
            ./src
            ./Cargo.toml
            ./Cargo.lock
            ./rust-toolchain.toml
          ];
        };
        cargoLock = {
          lockFile = ./Cargo.lock;
        };
        nativeBuildInputs = nativeBuildInputs pkgs ++ [ pkgs.makeWrapper ];
        buildInputs = buildInputs pkgs;
        postInstall = ''
          wrapProgram "$out/bin/peck" \
            --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath (runtimeLibraries pkgs)}"
        '';
        meta.mainProgram = "peck";
      };
    in {
      packages = forAllSystems ({ pkgs, ... }: {
        default = peckFor pkgs;
      });

      devShells = forAllSystems ({ pkgs, ... }: {
        default = pkgs.mkShell {
          nativeBuildInputs = nativeBuildInputs pkgs;
          buildInputs = buildInputs pkgs;
          packages = with pkgs; [
            (toolchain pkgs)
            rust-analyzer
            # utilities for inspecting accessibility trees
            accerciser
            at-spi2-core
          ];
          LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (buildInputs pkgs ++ runtimeLibraries pkgs);
        };
      });

      checks = forAllSystems ({ pkgs, ... }: {
        build = peckFor pkgs;
        niri = import ./tests/niri.nix { inherit pkgs; peck = peckFor pkgs; };
        umbriel = import ./tests/umbriel.nix { inherit pkgs; peck = peckFor pkgs; };

        clippy = (peckFor pkgs).overrideAttrs (old: {
          pname = "${old.pname}-clippy";
          buildPhase = "cargo clippy --all-targets -- --deny warnings";
          installPhase = "touch $out";
          postInstall = "";
          doCheck = false;
        });

        fmt = pkgs.runCommand "peck-fmt"
          { nativeBuildInputs = [ (toolchain pkgs) ]; } ''
          cd ${./.}
          cargo fmt --check
          touch $out
        '';
      });
    };
}
