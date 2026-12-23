{ pkgs, lib, ... }:
let
  pname = "nx-bash-safe";
in
lib.nx.buildRustPackage pkgs ./. (
  lib.nx.rustWasm pkgs
    {
      inherit pname;
      treeSitter = true;
      tests = [ "wasm" ];
      root = ./.;
      twin = ../nx-edit-scan;
    }
    {
      inherit pname;
      inherit ((lib.importTOML ./Cargo.toml).package) version;

      src = lib.nx.crateSource ./. [ ];

      cargoLock = {
        lockFile = ./Cargo.lock;
      };

      # Link two release test binaries instead of twelve. Keep every Wasm
      # replay in its own suite and leave Cargo's local test targets intact.
      postPatch = ''
        mkdir tests/grouped
        ln -s ../common tests/grouped/common
        group_tests() {
          local suite=$1 name
          shift
          test ! -e "tests/$suite.rs"
          for name; do
            mv "tests/$name.rs" tests/grouped/
            printf '#[path = "grouped/%s.rs"] mod %s;\n' "$name" "$name" >> "tests/$suite.rs"
          done
        }
        group_tests wasm hook cases grammar engine
        group_tests native explain facts layers pattern policy purity snapshot validate
      '';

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
