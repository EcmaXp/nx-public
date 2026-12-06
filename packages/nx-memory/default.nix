{ pkgs, lib, ... }:
pkgs.rustPlatform.buildRustPackage {
  pname = "nx-memory";
  version = "0.1.0";

  src = lib.nx.crateSource ./. [ "bench" ];

  cargoLock = {
    lockFile = ./Cargo.lock;
  };

  postInstall = ''
    ln -s nx-memory $out/bin/nxm
  '';

  meta = with lib; {
    description = "Search index over past Claude Code and Codex sessions";
    platforms = platforms.unix;
    mainProgram = "nx-memory";
  };
}
