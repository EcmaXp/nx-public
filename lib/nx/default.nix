{ lib, ... }@args:
let
  imports = [
    ./age.nix
    ./gate.nix
    ./paths.nix
    ./source.nix
    ./wasm.nix
  ];
in
lib.foldl' lib.recursiveUpdate { } (map (path: import path args) imports)
