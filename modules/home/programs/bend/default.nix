{ config, lib, ... }:
lib.nx.gate config.nx.home.programs.bend {
  home.sessionVariables = {
    BEND_NO_TELEMETRY = "1";
  };
}
