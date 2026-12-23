{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.mise;
  # nix-darwin gives generated /etc sources mkDefault priority.
  mkDefaultSource = lib.mkOverride 900;
  inherit (lib.nx.mise.readConfigFiles pkgs cfg.configFiles) lockFiles lockFile lockDir;
in
{
  imports = [ ./config.nix ];

  options.programs.mise = {
    enable = lib.mkEnableOption "mise";
    package = lib.mkPackageOption pkgs "mise" { nullable = true; };
  };

  config = lib.mkIf cfg.enable {
    environment = {
      systemPackages = lib.optional (cfg.package != null) cfg.package;
      etc =
        lib.listToAttrs (
          map (file: {
            name = "mise/conf.d/${builtins.unsafeDiscardStringContext (builtins.baseNameOf file)}";
            value = {
              source = mkDefaultSource file;
            };
          }) cfg.configFiles
        )
        // {
          "mise/miserc.toml" = {
            source = mkDefaultSource ./miserc.toml;
          };
          "mise/mise.lock" = lib.mkIf (lockFiles != [ ]) {
            source = lockFile;
          };
          "mise/locks" = lib.mkIf (lockFiles != [ ]) {
            source = "${lockDir}/locks";
          };
        };
    };
  };
}
