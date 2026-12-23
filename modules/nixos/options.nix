{ lib, ... }:
{
  options.nx = {
    primaryUser = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
    };

    roles = {
      desktop.enable = lib.mkEnableOption "desktop profile";
      server.enable = lib.mkEnableOption "NixOS server profile";
    };

    users = lib.nx.userProfilesOption;
  };
}
