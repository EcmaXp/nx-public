{
  config,
  lib,
  pkgs,
  ...
}:
let
  shellInit = config.environment.interactiveShellInit;
  nixIndexHook = "source ${config.programs.nix-index.package}/etc/profile.d/command-not-found.sh";
in
{
  config = lib.mkMerge [
    (lib.mkIf config.programs.fish.enable {
      system.activationScripts.preActivation.text = ''
        /usr/bin/codesign --verify ${lib.getExe config.programs.fish.package} || {
          echo 'fish signature broken, aborting' >&2
          exit 1
        }
      '';
    })
    (lib.mkIf config.programs.nix-index.enable {
      assertions = [
        {
          assertion = lib.hasInfix (builtins.unsafeDiscardStringContext nixIndexHook) (
            builtins.unsafeDiscardStringContext shellInit
          );
          message = "nix-darwin no longer sources the nix-index hook as expected";
        }
      ];

      environment.etc = {
        "fish/interactiveShellInit.fish" = {
          source = lib.mkForce (
            pkgs.runCommand "interactiveShellInit.fish"
              { nativeBuildInputs = [ config.programs.fish.babelfishPackage ]; }
              ''
                command babelfish < ${
                  pkgs.writeText "interactiveShellInit" (lib.replaceStrings [ nixIndexHook ] [ "" ] shellInit)
                } > $out
                ! grep -q command-not-found $out
              ''
          );
        };
      };
    })
  ];
}
