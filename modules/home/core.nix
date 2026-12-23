{ lib, ... }:
{
  home.stateVersion = "24.11";

  programs.home-manager.enable = true;

  manual.manpages.enable = false;

  nix = {
    package = null;
    extraOptions = lib.mkForce "";
  };
}
