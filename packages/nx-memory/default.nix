{ pkgs, lib, ... }:
lib.nx.buildRustPackage pkgs ./. {
  pname = "nx-memory";
  version = "0.1.0";
  thinLto = true;

  src = lib.nx.crateSource ./. [ "bench" ];

  releaseSrc = lib.nx.crateSource ./. [
    "bench"
    "tests"
  ];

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
