{
  config,
  host,
  lib,
  ...
}:
lib.nx.gate config.nx.home.programs.rex.server {
  services.rex = {
    enable = true;
    tailscale = {
      enable = true;
      hostname = "${lib.toLower host}-rex";
    };
  };

  programs.ssh = {
    enable = true;
    enableDefaultConfig = false;
  };
}
