{ config, ... }:

let
  uplink = "/run/pibox-uplink/ollama.sock";
  address = "127.0.0.2";
  port = 11434;
  resolver = "0.250.250.200";
  proxyPort = 8888;
  uid = name: toString config.users.users.${name}.uid;
in
{
  networking.hosts.${address} = [ "ollama.internal" ];

  services.caddy = {
    enable = true;
    enableReload = false;
    globalConfig = ''
      admin off
      auto_https off
    '';
    virtualHosts."http://ollama.internal:${toString port}" = {
      listenAddresses = [ address ];
      logFormat = null;
      extraConfig = ''
        @chat {
          method POST
          path /v1/chat/completions
        }
        handle @chat {
          request_body {
            max_size 256MB
          }
          reverse_proxy unix/${uplink} {
            header_up Host ollama.internal
            flush_interval -1
          }
        }
        handle {
          respond 403
        }
      '';
    };
  };

  services.tinyproxy = {
    enable = true;
    settings = {
      Listen = "127.0.0.1";
      Port = proxyPort;
      Allow = "127.0.0.1";
      DisableViaHeader = true;
      Timeout = 3600;
    };
  };
  systemd.services = {
    tinyproxy = {
      serviceConfig = {
        CapabilityBoundingSet = "";
        InaccessiblePaths = [
          "/var/lib/pibox"
          "/workspace"
        ];
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        NoNewPrivileges = true;
        PrivateDevices = true;
        PrivateTmp = true;
        ProtectControlGroups = true;
        ProtectHome = true;
        ProtectKernelModules = true;
        ProtectKernelTunables = true;
        ProtectSystem = "strict";
        RestrictAddressFamilies = [
          "AF_INET"
          "AF_INET6"
          "AF_UNIX"
        ];
        SystemCallFilter = [ "@system-service" ];
      };
    };
  };
  users.users = {
    tinyproxy = {
      uid = 910;
    };
  };

  networking.nftables.enable = true;
  networking.nftables.tables.pibox-egress = {
    family = "inet";
    content = ''
      chain output {
        type filter hook output priority filter; policy accept;
        oifname "lo" ct direction original tcp dport ${toString proxyPort} meta skuid != ${uid "agent"} counter reject
        oifname "lo" ct direction original meta skuid ${uid "tinyproxy"} tcp dport != ${toString port} counter reject
        oifname "lo" ct direction original meta skuid ${uid "tinyproxy"} meta l4proto != tcp counter reject
        oifname "lo" accept
        meta skuid ${uid "agent"} counter reject
        meta skuid ${uid "caddy"} counter reject
        meta skuid ${uid "tinyproxy"} jump internet
      }

      set local4 {
        type ipv4_addr
        flags interval
        elements = {
          0.0.0.0/8,
          10.0.0.0/8,
          100.64.0.0/10,
          169.254.0.0/16,
          172.16.0.0/12,
          192.0.0.0/24,
          192.168.0.0/16,
          198.18.0.0/15,
          224.0.0.0/4,
          240.0.0.0/4,
        }
      }

      chain internet {
        ip daddr ${resolver} meta l4proto { tcp, udp } th dport 53 accept
        ip daddr @local4 counter reject
        meta nfproto ipv6 counter reject
      }
    '';
  };
}
