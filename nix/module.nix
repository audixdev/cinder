# `rev` is the git revision that `cinder --version` shows.
{ rev }:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.cinder;
in
{
  options.programs.cinder = {
    enable = lib.mkEnableOption "Cinder, a fast terminal emulator that plays video";

    package = lib.mkOption {
      type = lib.types.package;
      # Built with the system's own packages, so that it always fits the
      # graphics drivers.
      default = pkgs.callPackage ./package.nix { inherit rev; };
      defaultText = lib.literalMD "Cinder, built with the packages of this system";
      description = "The Cinder package to use.";
    };
  };

  config = lib.mkIf cfg.enable {
    # Also brings the terminfo entry, which NixOS links for every package.
    environment.systemPackages = [ cfg.package ];
  };
}
