{ lib, pkgs, ... }:

{
  security.sudo.enable = false;

  users.allowNoPasswordLogin = true;
  users.users.root.hashedPassword = "!";

  nix.settings.allowed-users = [ "root" ];

  services.nscd.enable = false;
  system.nssModules = lib.mkForce [ ];

  systemd.services.pibox-strip-groups = {
    wantedBy = [ "multi-user.target" ];
    path = [
      pkgs.coreutils
      pkgs.shadow
    ];
    serviceConfig.Type = "oneshot";
    script = ''
      for group in $(id -Gn agent); do
        [ "$group" = users ] || gpasswd -d agent "$group"
      done
    '';
  };
}
