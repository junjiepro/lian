{
  description = "Lian local-first task and agent status hub";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
    in {
      packages = forAllSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
          lib = pkgs.lib;
        in rec {
          lian = pkgs.rustPlatform.buildRustPackage {
            pname = "lian";
            version = (builtins.fromTOML (builtins.readFile ../../Cargo.toml)).workspace.package.version;
            src = lib.fileset.toSource {
              root = ../..;
              fileset = lib.fileset.unions [
                ../../Cargo.toml
                ../../Cargo.lock
                ../../crates
                ../../plugins
                ../../spaces
              ];
            };
            cargoLock.lockFile = ../../Cargo.lock;
            cargoBuildFlags = [ "--workspace" ];
            cargoTestFlags = [ "--workspace" ];
            nativeBuildInputs = [ pkgs.makeWrapper ];

            postInstall = ''
              mkdir -p "$out/share/lian"
              cp -r plugins spaces "$out/share/lian/"
              printf 'nix\n' > "$out/share/lian/.lian-manager"
              wrapProgram "$out/bin/liand" --chdir "$out/share/lian" \
                --set LIAN_BUILTIN_SPACES_DIR "$out/share/lian/spaces"
            '';

            meta = {
              description = "Local-first task and agent status hub";
              homepage = "https://github.com/junjiepro/lian";
              license = lib.licenses.asl20;
              platforms = systems;
              mainProgram = "lian";
            };
          };
          default = lian;
        });

      apps = forAllSystems (system: {
        lian = {
          type = "app";
          program = "${self.packages.${system}.lian}/bin/lian";
        };
        liand = {
          type = "app";
          program = "${self.packages.${system}.lian}/bin/liand";
        };
      });
    };
}
