{
  lib,
  pkgs,
  exclusions,
  declaredIds,
  brewUser,
  masPath,
}:
pkgs.writeShellApplication {
  name = "nx-spotlight-sync";
  runtimeInputs = [
    pkgs.coreutils
    pkgs.jq
  ];
  text = ''
    wantJson=${lib.escapeShellArg (builtins.toJSON exclusions)}
    declaredIds=${lib.escapeShellArg declaredIds}
    brewUser=${lib.escapeShellArg brewUser}
    masPath=${lib.escapeShellArg masPath}
  ''
  + builtins.readFile ./spotlight.sh;
}
