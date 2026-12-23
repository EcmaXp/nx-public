{
  config,
  lib,
  pkgs,
  ...
}:
{
  options.nx.darwin.packages.base.enable =
    lib.mkEnableOption "base command-line tools in the system profile"
    // {
      default = true;
    };

  config = lib.mkIf config.nx.darwin.packages.base.enable {
    environment.systemPackages =
      import ../../../common/system/basepkgs.nix pkgs ++ import ./syspkgs.nix pkgs;
  };
}
