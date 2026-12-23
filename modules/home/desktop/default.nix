{ config, lib, ... }:
let
  desktop = {
    packages.desktop.enable = "desktop package set";
    programs = {
      aerospace.enable = "AeroSpace configuration";
      aws.enable = "AWS CLI configuration";
      bend.enable = "Bend configuration";
      cargo.enable = "Cargo configuration";
      claude.code.enable = "Claude Code configuration";
      codex.enable = "Codex configuration";
      freehand.enable = "FreeHand turn status in Rex";
      ghostty.enable = "Ghostty configuration";
      git.desktop.enable = "desktop Git configuration";
      gnupg.enable = "GnuPG configuration";
      gomi.enable = "gomi trash configuration";
      locale.enable = "locale and CJK width configuration";
      man.enable = "manual page configuration";
      micro.enable = "micro editor configuration";
      onepassword.enable = "1Password SSH agent integration";
      projections.enable = "Projections CLI cache location";
      pyp.enable = "pyp configuration";
      python.enable = "Python environment configuration";
      rex.enable = "Rex configuration";
      sidepulse.enable = "SidePulse status bar and background service";
      terraform.enable = "Terraform configuration";
      tsk.enable = "tsk task board integration";
      uv.enable = "uv configuration";
      zed.enable = "Zed configuration";
    };
    scripts.desktop.enable = "desktop scripts";
    secrets.age.enable = "desktop age setup";
    shells = {
      desktop.enable = "desktop shell defaults";
      aliases = {
        desktop.enable = "desktop shell aliases";
        kubectl.enable = "kubectl shell aliases";
      };
      path.enable = "shell PATH deduplication";
      plugins =
        lib.genAttrs
          [
            "atuin"
            "broot"
            "carapace"
            "direnv"
            "eza"
            "fzf"
            "granted"
            "kubeswitch"
            "navi"
            "skim"
            "starship"
            "tfswitch"
            "tmux"
            "watson"
            "yazi"
            "zellij"
            "zoxide"
          ]
          (name: {
            enable = "${name} shell integration";
          });
      shortcuts.enable = "shell shortcuts";
    };
  };
in
{
  imports = [
    ../programs/git/desktop.nix
    ../secrets/age.nix
    ../shells/desktop.nix
  ];

  options.nx.home = lib.mapAttrsRecursive (_: lib.mkEnableOption) desktop;

  config = lib.mkIf config.nx.roles.desktop.enable {
    nx.home = lib.mapAttrsRecursive (_: _: lib.mkDefault true) desktop;
    programs.mise.enable = lib.mkDefault true;
  };
}
