{ config, lib, ... }:
lib.nx.gate config.nx.darwin.system.hardening {
  networking.applicationFirewall = {
    enable = true;
    allowSigned = true;
    allowSignedApp = false;
    enableStealthMode = true;
  };

  system.activationScripts.networking.text = lib.mkMerge [
    (lib.mkBefore "set +e")
    (lib.mkAfter "set -e")
  ];

  services.openssh.enable = false;

  security.pam.services = {
    sudo_local = {
      touchIdAuth = true;
    };
  };

  system.defaults = {
    CustomSystemPreferences = {
      "/Library/Preferences/com.apple.SoftwareUpdate" = {
        AutomaticCheckEnabled = true;
        AutomaticDownload = true;
        ConfigDataInstall = true;
        CriticalUpdateInstall = true;
      };
    };

    loginwindow = {
      DisableConsoleAccess = lib.mkForce true;
      GuestEnabled = lib.mkForce false;
    };
  };
}
