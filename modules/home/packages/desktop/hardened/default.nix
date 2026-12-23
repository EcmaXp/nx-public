{
  config,
  lib,
  pkgs,
  ...
}:
let
  basePackages = pkgs.buildEnv {
    name = "base-packages";
    paths =
      import ../../../../common/system/basepkgs.nix pkgs
      ++ import ../../../../darwin/packages/base/syspkgs.nix pkgs;
    ignoreCollisions = true;
  };
in
lib.nx.gate config.nx.home.packages.desktop.hardened {
  home.symlink = {
    ".config/homebrew/Brewfile" = ./Brewfile;
  };

  home.file = {
    ".local/bin/ghostty" = {
      source = lib.mkForce (
        config.lib.file.mkOutOfStoreSymlink "${config.home.homeDirectory}/Applications/Ghostty.app/Contents/MacOS/ghostty"
      );
    };
  };

  home.sessionVariables = {
    HOMEBREW_BUNDLE_FILE = "${config.xdg.configHome}/homebrew/Brewfile";
    HOMEBREW_NO_SUDO = "1";
  };

  home.packages = with pkgs; [
    age
    awscli2
    basePackages
    bat
    fd
    gh
    granted
    jq
    python314
    ripgrep
    ruff
    uv
  ];
}
