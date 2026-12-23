{ config, lib, ... }:
let
  inherit (config._module.args) osConfig;
  inherit (config.nx.roles) desktop;
  gates = {
    packages.desktop.hardened.enable = "hardened desktop package set";
  };
  systemHardened = osConfig.nx.roles.desktop.hardened.enable or false;
in
{
  imports = [
    ./macos-defaults.nix
  ];

  options.nx.home = lib.mapAttrsRecursive (_: lib.mkEnableOption) gates;

  config = lib.mkMerge [
    {
      assertions = [
        {
          assertion = !(desktop.enable && (desktop.hardened.enable || systemHardened));
          message = "nx.roles.desktop.hardened replaces nx.roles.desktop: turn off nx.roles.desktop.enable in the home of a hardened Mac.";
        }
      ];
    }
    (lib.mkIf desktop.hardened.enable {
      nx.home = lib.mapAttrsRecursive (_: lib.mkDefault) {
        packages.desktop.hardened.enable = true;
        programs = {
          claude.code.enable = true;
          ghostty.enable = true;
          git.desktop.enable = true;
          gomi.enable = true;
          locale.enable = true;
          micro.enable = true;
          onepassword.enable = true;
          python.enable = true;
          rex.enable = true;
          uv.enable = true;
          zed.enable = true;
        };
        scripts.desktop.enable = true;
        secrets.age.enable = true;
        shells = {
          desktop.enable = true;
          path.enable = true;
          plugins = {
            direnv.enable = true;
            fzf.enable = true;
            granted.enable = true;
            starship.enable = true;
            zoxide.enable = true;
          };
          shortcuts.enable = true;
        };
      };
    })
  ];
}
