{ lib, pkgs, ... }:
let
  mkRelativePath = lib.nx.mkRelativePath "/s" "/home/u";
  throws = value: !(builtins.tryEval value).success;
  first = dir: builtins.head (builtins.attrNames (builtins.readDir dir));
  mac = first ../../systems/aarch64-darwin;
  home = first ../../homes/aarch64-darwin;
  inventory = import ../../lib/nx/check.nix {
    nixpkgs = { inherit lib; };
    self = {
      pkgs.aarch64-darwin.nixpkgs.writeText = _: builtins.fromJSON;
      darwinConfigurations.${mac}.system.drvPath = "shared.drv";
      homeConfigurations = {
        ${home}.activationPackage.drvPath = "shared.drv";
        "extra@virtual".activationPackage.drvPath = "extra.drv";
      };
      nixosConfigurations.broken = throw "inventory should not force unrelated hosts";
    };
  };
  cases = {
    "a path inside the flake maps under ~/nx" = mkRelativePath "/s/a" == "/home/u/nx/a";
    "the flake root maps to ~/nx" = mkRelativePath "/s" == "/home/u/nx";
    "a path outside the flake throws" = throws (mkRelativePath "/other/x");
    "a sibling that only shares the prefix throws" = throws (mkRelativePath "/s2/a");
    "platforms keep one row for each matching configuration" =
      inventory.eval.aarch64-darwin == {
        "darwinConfigurations.${mac}.system.drvPath" = "shared.drv";
        "homeConfigurations.\"${home}\".activationPackage.drvPath" = "shared.drv";
      };
    "custom homes without an entrypoint stay in the inventory" =
      inventory.eval.homeConfigurations == {
        "homeConfigurations.\"extra@virtual\".activationPackage.drvPath" = "extra.drv";
      };
    "a failing host is still discoverable" =
      inventory.names.nixosConfigurations == [
        "nixosConfigurations.broken.config.system.build.toplevel.drvPath"
      ];
  };
  failed = lib.attrNames (lib.filterAttrs (_: holds: !holds) cases);
in
assert lib.assertMsg (failed == [ ]) "lib-paths: ${lib.concatStringsSep "; " failed}";
pkgs.runCommand "lib-paths" { } ''
  touch $out
''
