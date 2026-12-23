{ config, lib, ... }:
{
  imports = [ ../../common/mise ];

  config = lib.mkIf config.programs.mise.enable {
    environment.systemPath = lib.mkBefore [ "/usr/local/share/mise/shims" ];
  };
}
