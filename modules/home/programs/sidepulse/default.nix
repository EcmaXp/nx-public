{
  config,
  lib,
  pkgs,
  ...
}:
let
  stateDir = "${config.home.homeDirectory}/.local/state/sidepulse/agent-monitor";
in
lib.nx.gate config.nx.home.programs.sidepulse {
  home.packages = [ pkgs.nx.sidepulse ];

  launchd.agents = {
    sidepulse-status-bar = {
      enable = true;
      config = {
        ProgramArguments = [
          (lib.getExe pkgs.nx.sidepulse)
          "status-bar"
          "--foreground"
        ];
        KeepAlive = true;
        RunAtLoad = true;
        EnvironmentVariables = {
          PYTHONUNBUFFERED = "1";
        };
        StandardOutPath = "${stateDir}/status-bar.out.log";
        StandardErrorPath = "${stateDir}/status-bar.err.log";
      };
    };
    sidepulse-service = {
      enable = true;
      config = {
        ProgramArguments = [
          (lib.getExe pkgs.nx.sidepulse)
          "service"
          "run"
        ];
        KeepAlive = true;
        RunAtLoad = true;
        ProcessType = "Background";
        EnvironmentVariables = {
          PYTHONUNBUFFERED = "1";
        };
        StandardOutPath = "${stateDir}/service.out.log";
        StandardErrorPath = "${stateDir}/service.err.log";
      };
    };
  };
}
