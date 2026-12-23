{ pkgs, lib, ... }:
lib.nx.buildRustPackage pkgs ./. {
  pname = "nx-rex-tmux";
  version = "0.1.0";

  src = lib.nx.crateSource ./. [ ];

  cargoLock = {
    lockFile = ./Cargo.lock;
  };

  meta = with lib; {
    description = "tmux stand-in that opens Claude Code teammates as Rex blocks";
    platforms = platforms.unix;
    mainProgram = "nx-rex-tmux";
  };
}
