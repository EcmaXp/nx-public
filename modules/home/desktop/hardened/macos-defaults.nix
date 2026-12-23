{
  config,
  lib,
  osConfig,
  ...
}:
let
  inherit (osConfig.system) defaults;
  domains = {
    ".GlobalPreferences" = [ "NSGlobalDomain" ];
    ActivityMonitor = [ "com.apple.ActivityMonitor" ];
    LaunchServices = [ "com.apple.LaunchServices" ];
    NSGlobalDomain = [ "NSGlobalDomain" ];
    WindowManager = [ "com.apple.WindowManager" ];
    finder = [ "com.apple.finder" ];
    hitoolbox = [ "com.apple.HIToolbox" ];
    iCal = [ "com.apple.iCal" ];
    magicmouse = [
      "com.apple.AppleMultitouchMouse"
      "com.apple.driver.AppleMultitouchMouse.mouse"
    ];
    menuExtraClock = [ "com.apple.menuextra.clock" ];
    screencapture = [ "com.apple.screencapture" ];
    screensaver = [ "com.apple.screensaver" ];
    spaces = [ "com.apple.spaces" ];
    trackpad = [
      "com.apple.AppleMultitouchTrackpad"
      "com.apple.driver.AppleBluetoothMultitouch.trackpad"
    ];
    universalaccess = [ "com.apple.universalaccess" ];
  };
  present = lib.filterAttrs (_: value: value != null);
  merge = lib.foldl' lib.recursiveUpdate { };
  scoped = lib.concatLists (
    lib.mapAttrsToList (
      scope:
      map (domain: {
        ${domain} = present defaults.${scope};
      })
    ) domains
  );
  byHostFolder = "~${config.home.username}/Library/Preferences/ByHost/";
  isByHost = domain: _: lib.hasPrefix byHostFolder domain;
  customByHost = lib.mapAttrs' (domain: lib.nameValuePair (lib.removePrefix byHostFolder domain)) (
    lib.filterAttrs isByHost defaults.CustomUserPreferences
  );
in
{
  config = lib.mkIf config.nx.roles.desktop.hardened.enable {
    targets.darwin = {
      defaults = merge (
        scoped ++ [ (lib.filterAttrs (domain: _: !isByHost domain null) defaults.CustomUserPreferences) ]
      );
      currentHostDefaults = merge [
        { "com.apple.controlcenter" = present defaults.controlcenter; }
        customByHost
      ];
    };
  };
}
