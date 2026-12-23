{
  config,
  lib,
  pkgs,
  ...
}:
lib.nx.gate config.nx.home.programs.rex.proxy {
  launchd.agents = lib.mkIf pkgs.stdenv.isDarwin {
    nx-rex-proxy = {
      enable = true;
      config = {
        ProgramArguments = [
          (lib.getExe pkgs.nx.nx-rex-proxy)
          "--rex-socket"
          "${config.home.homeDirectory}/Library/Application Support/rex/server.sock"
          "--tailscale"
          "/Applications/Tailscale.app/Contents/MacOS/tailscale"
          "--allow-origin"
          "https://rex.superlogical.com"
        ];
        KeepAlive = true;
        RunAtLoad = true;
        ProcessType = "Interactive";
        StandardErrorPath = "${config.home.homeDirectory}/.local/state/nx/rex-proxy.log";
      };
    };
  };
}
