{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.mise;
  inherit (lib.nx.mise.readConfigFiles pkgs cfg.configFiles) configDir lockFiles;
in
{
  imports = [ ../../common/mise/config.nix ];

  config = lib.mkIf cfg.enable {
    home.sessionPath = lib.mkBefore [ "${config.xdg.dataHome}/mise/shims" ];

    programs.mise = {
      enableBashIntegration = false;
      enableFishIntegration = false;
      enableNushellIntegration = false;
      enableZshIntegration = false;
    };

    xdg.configFile = {
      "mise/conf.d" = {
        source = "${configDir}/conf.d";
      };
      "mise/locks" = lib.mkIf (lockFiles != [ ]) {
        source = "${configDir}/locks";
      };
      "mise/mise.lock" = lib.mkIf (lockFiles != [ ]) {
        source = "${configDir}/mise.lock";
      };
      "mise/miserc.toml" = {
        source = ../../common/mise/miserc.toml;
      };
      "fish/conf.d/mise-activate.fish" = {
        text = "";
      };
    };
  };
}
