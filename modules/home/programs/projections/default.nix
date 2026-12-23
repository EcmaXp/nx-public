{ config, lib, ... }:
lib.nx.gate config.nx.home.programs.projections {
  home.sessionVariables = {
    PROJECTIONS_CACHE_DIR = "${config.xdg.cacheHome}/nx/projections";
  };
}
