{ inputs, pkgs, ... }:
(import ../../modules/system-manager/patched.nix { inherit inputs pkgs; }).src
