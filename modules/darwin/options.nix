{ lib, ... }:
{
  options.nx = {
    primaryUser = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
    };

    roles = {
      desktop = {
        enable = lib.mkEnableOption "Darwin desktop profile";
        hardened.enable = lib.mkEnableOption "minimal, hardened Darwin desktop profile that replaces the full one";
      };
      server.enable = lib.mkEnableOption "server profile";
    };

    users = lib.nx.userProfilesOption;

    darwin = {
      programs.claude.code = {
        pluginOnly = lib.mkEnableOption "one managed-settings.json that only seats the nx plugin, without drop-ins";
        localDropIns = lib.mkOption {
          type = lib.types.attrsOf lib.types.str;
          default = { };
          description = "Managed drop-ins installed at activation from an absolute runtime path, keyed by installed file name";
        };
      };
      system.spotlight = {
        enable = lib.mkEnableOption "declarative Spotlight indexing and exclusions";
        exclusions = lib.mkOption {
          type = lib.types.listOf (lib.types.strMatching "^/[^/]+(/[^/]+)*$");
          default = [
            "/Library"
            "/Users"
            "/opt"
            "/pkg"
            "/private"
            "/usr"
          ];
        };
      };
      users = lib.nx.userProfilesOption;
    };
  };
}
