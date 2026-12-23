{ lib, ... }:
{
  gate = opt: cfg: { config = lib.mkIf (opt.enable or false) cfg; };

  userProfilesOption = lib.mkOption {
    type = lib.types.attrsOf (
      lib.types.submodule {
        options.enable = lib.mkEnableOption "this user profile";
      }
    );
    default = { };
  };
}
