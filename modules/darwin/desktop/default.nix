{ config, lib, ... }:
let
  desktop = {
    lib.homebrew.enable = "Darwin Homebrew helper module";
    packages.desktop.enable = "Darwin desktop packages";
    programs = {
      caffeinate.enable = "passwordless sudo caffeinate for Raycast";
      claude.code.enable = "root-owned Claude Code managed settings";
      gnupg.enable = "Darwin GnuPG program defaults";
    };
    system = {
      atrun.enable = "Darwin atrun defaults";
      desktop.enable = "Darwin desktop defaults";
      limits.enable = "Darwin limit defaults";
      macOS.enable = "macOS defaults";
      ramfs.enable = "Darwin RAM disk";
      security.enable = "Darwin security defaults";
    };
  };
in
{
  imports = [
    ../system/atrun.nix
    ../system/desktop.nix
    ../system/limits.nix
    ../system/macOS.nix
    ../system/ramfs.nix
    ../system/security.nix
    ../system/spotlight.nix
  ];

  options.nx.darwin = lib.mapAttrsRecursive (_: lib.mkEnableOption) desktop;

  config = lib.mkIf config.nx.roles.desktop.enable {
    nx.darwin = lib.mapAttrsRecursive (_: _: lib.mkDefault true) desktop;
  };
}
