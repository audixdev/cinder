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
      checks = forAllSystems (pkgs: {
        cinder = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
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
