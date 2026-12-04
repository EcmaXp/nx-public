{ pkgs, lib, ... }:
let
  pname = "nx-bash-safe";
in
pkgs.rustPlatform.buildRustPackage (
  lib.nx.rustWasm pkgs
    {
      inherit pname;
      treeSitter = true;
      tests = [
        "hook"
        "cases"
        "grammar"
        "engine"
      ];
      root = ./.;
      twin = ../nx-comment-scan;
    }
    {
      inherit pname;
      inherit ((lib.importTOML ./Cargo.toml).package) version;

      src = lib.nx.crateSource ./. [ ];

      cargoLock = {
        lockFile = ./Cargo.lock;
      };

      # The policy is data, not code, so it ships beside the binary rather than
      # being compiled in. The store path is baked so the binary can find it
      # without searching, and the store is immutable, which is what makes this
      # tier the one an overlay may only add to.
      NX_BASH_SAFE_POLICY_DIR = placeholder "out" + "/share/nx-bash-safe/policy";

      postInstall = ''
        mkdir -p $out/share/nx-bash-safe
        cp -r ${./policy} $out/share/nx-bash-safe/policy
      '';

      meta = with lib; {
        description = "Claude Code hook that auto-allows read-only Bash commands";
        platforms = platforms.unix;
        mainProgram = "nx-bash-safe";
      };
    }
)
