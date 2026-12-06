{ config, pkgs, ... }:

let
  state = "/var/lib/pibox/uplink";
  gate = config.users.users.caddy;

  sshdConfig = pkgs.writeText "pibox-uplink-sshd_config" ''
    HostKey ${state}/ssh_host_ed25519_key
    AuthorizedKeysFile ${state}/authorized_keys
    AllowUsers ${gate.name}
    PasswordAuthentication no
    KbdInteractiveAuthentication no
    UsePAM no
    AllowTcpForwarding remote
    AllowStreamLocalForwarding remote
    StreamLocalBindUnlink yes
    AllowAgentForwarding no
    X11Forwarding no
    PermitTTY no
    ForceCommand ${pkgs.coreutils}/bin/false
  '';

  pibox-uplink-sshd = pkgs.writeShellApplication {
    name = "pibox-uplink-sshd";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.openssh
    ];
    text = ''
      key=${state}/ssh_host_ed25519_key
      if [ ! -e "$key" ]; then
        mkdir -p ${state}
        ssh-keygen -q -t ed25519 -N "" -f "$key" >/dev/null 2>&1
      fi
      exec ${pkgs.openssh}/bin/sshd -i -f ${sshdConfig}
    '';
  };
in
{
  environment.systemPackages = [ pibox-uplink-sshd ];

  users.users.sshd = {
    isSystemUser = true;
    group = "sshd";
  };
  users.groups.sshd = { };

  users.users.caddy.hashedPassword = "*";

  systemd.tmpfiles.rules = [
    "d /run/pibox-uplink 0700 ${gate.name} ${gate.group} -"
    "d ${state} 0755 root root -"
  ];
}
