{ config, lib, ... }:
let
  inherit (config.nx.roles) desktop;
in
{
  imports = [
    ../../system/hardening.nix
  ];

  options.nx.darwin.system.hardening.enable = lib.mkEnableOption "macOS security hardening";

  config = lib.mkIf desktop.hardened.enable {
    assertions = [
      {
        assertion = !desktop.enable;
        message = "nx.roles.desktop.hardened replaces nx.roles.desktop: turn off nx.roles.desktop.enable on a hardened Mac.";
      }
    ];

    nx.darwin = lib.mapAttrsRecursive (_: lib.mkDefault) {
      packages.base.enable = false;
      programs.claude.code = {
        enable = true;
        pluginOnly = true;
      };
      system = {
        desktop.enable = true;
        hardening.enable = true;
        macOS.enable = true;
      };
    };

    documentation.enable = lib.mkDefault false;
    environment.etc = {
      "nx/flake-inputs" = {
        enable = false;
      };
    };
    homebrew.enable = lib.mkForce false;
    programs = {
      nix-index.enable = lib.mkForce false;
      nix-index-database.comma.enable = lib.mkForce false;
    };
    system.activationScripts.userDefaults.text = lib.mkForce "";
  };
}
