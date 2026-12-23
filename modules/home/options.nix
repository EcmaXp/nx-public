{ lib, ... }:
{
  options.nx = {
    roles = {
      desktop = {
        enable = lib.mkEnableOption "Home Manager desktop profile";
        hardened.enable = lib.mkEnableOption "minimal, hardened Home Manager desktop profile that replaces the full one";
      };
      server.enable = lib.mkEnableOption "Home Manager server profile";
    };

    users = lib.nx.userProfilesOption;

    home = {
      programs.rex = {
        plugins.enable = lib.mkEnableOption "Rex example block plugins";
        proxy.enable = lib.mkEnableOption "Rex Tailscale Serve proxy";
        server.enable = lib.mkEnableOption "Rex server configuration";
      };
      scripts.users = lib.nx.userProfilesOption;
      secrets.users = lib.nx.userProfilesOption;
      standalone.enable = lib.mkEnableOption "standalone home on a non-NixOS/nix-darwin host";
      users = lib.nx.userProfilesOption;
    };
  };
}
