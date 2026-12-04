{ config, lib, ... }:
lib.nx.gate config.nx.home.scripts.desktop {
  home.scripts = {
    pibox = {
      bin = ../../../../tools/pibox/bin;
      fallback = false;
    };
  };
}
