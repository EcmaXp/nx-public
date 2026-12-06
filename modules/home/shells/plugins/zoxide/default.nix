{
  config,
  lib,
  pkgs,
  ...
}:
let
  zoxideInit =
    pkgs.runCommand "zoxide-init.fish"
      {
        nativeBuildInputs = [
          config.programs.zoxide.package
          config.programs.fish.package
        ];
      }
      ''
        command zoxide init fish > init.fish
        grep -q '^    and command zoxide add -- (__zoxide_pwd)$' init.fish
        sed 's|^    and command zoxide add -- (__zoxide_pwd)$|    or return\n    command zoxide add -- (__zoxide_pwd) \&\n    disown|' init.fish > $out
        grep -q '^    command zoxide add -- (__zoxide_pwd) &$' $out
        ! grep -q 'and command zoxide add' $out
        fish --no-config -n $out
        ! grep -q '${builtins.storeDir}' $out
      '';
in
lib.nx.gate config.nx.home.shells.plugins.zoxide {
  programs.zoxide = {
    enable = true;
    enableFishIntegration = false;
  };

  programs.fish = {
    interactiveShellInit = ''
      source ${zoxideInit}
    '';
  };
}
