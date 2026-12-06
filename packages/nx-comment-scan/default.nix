{ pkgs, lib, ... }:
let
  pname = "nx-comment-scan";
in
pkgs.rustPlatform.buildRustPackage (
  lib.nx.rustWasm pkgs
    {
      inherit pname;
      treeSitter = true;
      tests = [ "scan" ];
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
        description = "Claude Code hook that counts the comment lines an edit added";
        platforms = platforms.unix;
        mainProgram = "nx-comment-scan";
      };
    }
)
