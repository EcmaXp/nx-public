{
  config,
  lib,
  pkgs,
  ...
}:
lib.nx.gate config.nx.home.packages.desktop {
  home.packages =
    (with pkgs.unstable; [
      charm
      charm-freeze
      glow
      gum
      mods
      pop
      skate
    ])
    ++ (with pkgs; [
      bend2
      soft-serve
      vhs
    ]);
}
