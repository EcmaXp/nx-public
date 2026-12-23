{ pkgs, lib, ... }:
let
  pname = "nx-edit-scan";
in
lib.nx.buildRustPackage pkgs ./. (
  lib.nx.rustWasm pkgs
    {
      inherit pname;
      treeSitter = true;
      tests = [ "scan" ];
      replay = true;
      root = ./.;
      twin = ../nx-bash-safe;
    }
    {
      inherit pname;
      inherit ((lib.importTOML ./Cargo.toml).package) version;

      src = lib.nx.crateSource ./. [ ];

      cargoLock = {
        lockFile = ./Cargo.lock;
      };

      meta = with lib; {
        description = "Claude Code hook that reports the comment lines and missing final newlines an edit added";
        platforms = platforms.unix;
        mainProgram = "nx-edit-scan";
      };
    }
)
