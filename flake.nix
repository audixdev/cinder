{
  description = "Cinder, a fast and lightweight terminal emulator that plays video";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      rev = self.shortRev or self.dirtyShortRev or "unknown";
    in
    {
      overlays.default = final: _: {
        cinder = final.callPackage ./nix/package.nix { inherit rev; };
      };

      nixosModules.default = import ./nix/module.nix { inherit rev; };

      packages = forAllSystems (pkgs: rec {
        cinder = pkgs.callPackage ./nix/package.nix { inherit rev; };
        default = cinder;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.default;
          meta.description = "Run the Cinder terminal emulator";
        };
      });

      # Building the package also runs the test suite.
      checks = forAllSystems (
        pkgs:
        let
          inherit (pkgs.stdenv.hostPlatform) system;
          cinder = self.packages.${system}.default;
          machine = lib.nixosSystem {
            modules = [
              self.nixosModules.default
              {
                nixpkgs.hostPlatform = system;
                programs.cinder.enable = true;
                system.stateVersion = lib.trivial.release;
              }
            ];
          };
        in
        {
          inherit cinder;
          smoke-test = pkgs.callPackage ./nix/smoke-test.nix { inherit cinder; };
          overlay = (pkgs.extend self.overlays.default).cinder;
          # What a system with the module enabled puts in its path.
          nixos-module = pkgs.runCommand "cinder-nixos-module" { } ''
            path=${machine.config.system.path}
            test -x $path/bin/cinder
            test -e $path/share/terminfo/x/xterm-cinder
            test -e $path/share/applications/cinder.desktop
            touch $out
          '';
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
            cargo-deb
            clippy
            rust-analyzer
            rustfmt
          ];
          # Libraries that are opened at run time rather than linked.
          LD_LIBRARY_PATH = lib.makeLibraryPath self.packages.${pkgs.stdenv.hostPlatform.system}.default.runtimeLibs;
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
