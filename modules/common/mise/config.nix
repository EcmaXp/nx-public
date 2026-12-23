{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.mise;
  inherit (lib.nx.mise.readConfigFiles pkgs cfg.configFiles) configNames;
in
{
  options.programs.mise = {
    configFiles = lib.mkOption {
      type = lib.types.listOf lib.types.path;
      default = [ ];
      description = "TOML files linked into mise/conf.d, with sibling .lock files for tools.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = builtins.length (lib.unique configNames) == builtins.length configNames;
        message = "programs.mise.configFiles must have unique file names.";
      }
    ];

    programs.mise = {
      package = lib.mkDefault pkgs.nx.mise;
      configFiles = lib.mkBefore [ ./settings.toml ];
    };
  };
}
