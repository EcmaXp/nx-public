{ modulesPath, ... }:

{
  imports = [
    "${modulesPath}/virtualisation/lxc-container.nix"
    ./egress.nix
    ./lockdown.nix
    ./orbstack.nix
    ./packages.nix
    ./sandbox.nix
    ./uplink.nix
  ];

  nixpkgs.hostPlatform = "aarch64-linux";
  system.stateVersion = "26.11";
  installer.cloneConfig = false;

  networking.hostName = "pibox";
  time.timeZone = "Asia/Seoul";

  nix.settings.experimental-features = [
    "flakes"
    "nix-command"
  ];

  users.mutableUsers = false;
  users.users.agent = {
    uid = 501;
    isSystemUser = true;
    group = "users";
    createHome = true;
    home = "/home/agent";
    homeMode = "700";
    useDefaultShell = true;
  };

  networking = {
    dhcpcd.enable = false;
    useDHCP = false;
    useHostResolvConf = false;
  };

  systemd.network = {
    enable = true;
    networks."50-eth0" = {
      matchConfig.Name = "eth0";
      networkConfig = {
        DHCP = "ipv4";
        IPv6AcceptRA = true;
      };
      linkConfig.RequiredForOnline = "routable";
    };
  };

  systemd.suppressedSystemUnits = [ "sys-kernel-debug.mount" ];
}
