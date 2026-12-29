{
  description = "Dylint, a tool for running Rust lints from dynamic libraries";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";

  outputs =
    { self, nixpkgs }:
    {
      packages =
        nixpkgs.lib.genAttrs
          [
            "x86_64-linux"
            "aarch64-linux"
            "aarch64-darwin"
          ]
          (
            system:
            let
              pkgs = nixpkgs.legacyPackages.${system};
              inherit (pkgs) lib;
              src = lib.cleanSource self;

              dylint = pkgs.rustPlatform.buildRustPackage {
                pname = "dylint";
                inherit src;
                inherit ((lib.importTOML ./cargo-dylint/Cargo.toml).package) version;
                cargoLock.lockFile = ./Cargo.lock;

                # Build from the store so Dylint can find the driver source at runtime.
                env.CARGO_TARGET_DIR = "target";
                cargoBuildFlags = [
                  "--manifest-path"
                  "${src}/Cargo.toml"
                  "--locked"
                  "-p"
                  "cargo-dylint"
                  "-p"
                  "dylint-link"
                ];
                nativeBuildInputs = [
                  pkgs.makeWrapper
                  pkgs.pkg-config
                ];
                buildInputs = [
                  pkgs.libgit2
                  pkgs.zlib
                ];

                # Let cargo-auditable find the vendored dependencies from the store source.
                preBuild = ''
                  export CARGO_HOME="$NIX_BUILD_TOP/.cargo"
                '';

                # Integration tests download Rust toolchains and lint repositories.
                doCheck = false;
                postInstall = ''
                  wrapProgram "$out/bin/cargo-dylint" \
                    --prefix PATH : "$out/bin" \
                    --suffix PATH : "${
                      lib.makeBinPath [
                        pkgs.rustup
                        pkgs.git
                        pkgs.stdenv.cc
                      ]
                    }"
                  makeWrapper "$out/bin/cargo-dylint" "$out/bin/dylint" --add-flag dylint
                '';

                doInstallCheck = true;
                installCheckPhase = ''
                  runHook preInstallCheck
                  "$out/bin/dylint" --version
                  test -x "$out/bin/dylint-link"
                  runHook postInstallCheck
                '';

                meta.mainProgram = "dylint";
              };
            in
            {
              inherit dylint;
              default = dylint;
            }
          );
    };
}
