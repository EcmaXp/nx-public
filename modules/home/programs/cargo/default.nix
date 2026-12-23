{ config, lib, ... }:
lib.nx.gate config.nx.home.programs.cargo {
  home.symlink = {
    ".cargo/config.toml" = ./config.toml;
  };
}
