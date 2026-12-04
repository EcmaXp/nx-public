{ lib, pkgs, ... }:
let
  mkRelativePath = lib.nx.mkRelativePath "/s" "/home/u";
  throws = value: !(builtins.tryEval value).success;
  cases = {
    "a path inside the flake maps under ~/nx" = mkRelativePath "/s/a" == "/home/u/nx/a";
    "the flake root maps to ~/nx" = mkRelativePath "/s" == "/home/u/nx";
    "a path outside the flake throws" = throws (mkRelativePath "/other/x");
    "a sibling that only shares the prefix throws" = throws (mkRelativePath "/s2/a");
  };
  failed = lib.attrNames (lib.filterAttrs (_: holds: !holds) cases);
in
assert lib.assertMsg (failed == [ ]) "lib.nx.mkRelativePath: ${lib.concatStringsSep "; " failed}";
pkgs.runCommand "lib-paths" { } ''
  touch $out
''
