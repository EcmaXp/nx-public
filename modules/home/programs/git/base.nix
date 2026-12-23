{ lib, pkgs, ... }:
let
  mkHook = event: file: {
    inherit event;
    command = lib.getExe (
      pkgs.writeShellApplication {
        name = "git-hook-${lib.removeSuffix ".sh" (baseNameOf file)}";
        runtimeInputs = [
          pkgs.coreutils
          pkgs.gnused
        ];
        text = builtins.readFile file;
      }
    );
  };
in
{
  programs.git = {
    enable = true;
    lfs.enable = true;
    settings = {
      init.defaultbranch = "main";
      core.excludesfile = "~/.gitignore";
    };
    includes = [
      {
        condition = "gitdir:~/nx/";
        contents = {
          hook = {
            commit-subject-length = mkHook "commit-msg" ./hooks/commit-subject-length.sh;
          };
        };
      }
    ];
  };

  home.file = {
    ".gitignore" = {
      source = ./git.gitignore;
    };
  };
}
