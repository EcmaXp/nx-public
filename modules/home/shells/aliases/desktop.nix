{
  config,
  lib,
  pkgs,
  ...
}:
lib.nx.gate config.nx.home.shells.aliases.desktop {
  programs.fish = {
    lazyAliases = {
      "rm" = "safe-rm -i";
      "unlink" = "safe-rm -i";
      "bat" = "bat --style=-numbers";
      "top" = "btop";
      "df" = "duf";
      "du" = "dust";
      "diff" = "difft";
      "hexdump" = "hexyl";
      "edit" = "$EDITOR";
      "age" = "rage";
    };
    shellAbbrs = {
      # just
      "j" = "just";

      # terraform
      "htfi" = "terraform init";
      "htfp" = "terraform plan";
      "htfpo" = "terraform plan -out (basename (pwd))-(date +%Y%m%d).tfplan";
      "htfpp" = "terraform plan -parallelism=256";
      "htfppo" = "terraform plan -parallelism=256 -out (basename (pwd))-(date +%Y%m%d).tfplan";
      "htfa" = "terraform apply";

      # opentofu
      "otfi" = "tofu init";
      "otfp" = "tofu plan";
      "otfpp" = "tofu plan -parallelism=256";
      "otfa" = "tofu apply";

      # dasel
      "dq" = "dasel";

      # tomlq
      "tomlq" = "tq";

      # git
      "lg" = "lazygit";
      "gab" = "git absorb --base (git-current-origin-branch)";
      "gar" = "git absorb --and-rebase --base (git-current-origin-branch)";
      # https://www.rockyourcode.com/my-git-aliases-and-abbreviations/
      "ga" = "git add";
      "gadn" = "git add . && git diff --cached";
      # interactive git add
      "gai" = "git add -i";
      # git add --patch
      "gap" = "git add -p";
      "gapn" = "git add --intent-to-add . && git add --patch";
      "gbr" = "git branch";
      "gc" = "git commit";
      "gca" = "git commit --amend";
      "gcm" = "git commit -m";
      "gco" = "git checkout";
      "gd" = "git pull";
      "gdif" = "git diff";
      "gfom" = "git fetch origin master";
      "gfu" = "git fetch upstream";
      # git --intent-to-add
      "gin" = "git add -N .";
      "gmg" = "git merge";
      "grb" = "git rebase";
      "grs" = "git reset";

      # igrep
      "igrep" = "ig";

      # python
      "py" = {
        expansion = "python -c '%'";
        setCursor = true;
      };
      "p" = {
        expansion = "pyp '%'";
        setCursor = true;
      };
    }
    // (
      if pkgs.stdenv.hostPlatform.isDarwin then
        {
          "pbc" = "pbcopy";
          "pbp" = "pbpaste";
        }
      else
        { }
    );
    functions = {
      "git-current-branch" = {
        body = "git branch --show-current";
      };
      "git-current-origin-branch" = {
        body = "git for-each-ref --format='%(upstream:short)' (git symbolic-ref -q HEAD)";
      };
    };
  };
}
