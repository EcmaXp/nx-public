{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.nx.darwin.system.spotlight;
  sync = import ./spotlight-sync.nix {
    inherit lib pkgs;
    inherit (cfg) exclusions;
    declaredIds = lib.concatMapStringsSep "\n" toString (lib.attrValues config.homebrew.masApps);
    brewUser = config.homebrew.user;
    masPath = "${config.homebrew.prefix}/bin:${lib.makeBinPath [ pkgs.mas ]}";
  };
in
lib.nx.gate cfg {
  system.activationScripts = {
    homebrew = {
      text = lib.mkMerge [
        (lib.mkBefore "if ${lib.getExe sync}; then :")
        (lib.mkAfter ''
          else
            printf >&2 '\e[1;33mwarning: brew bundle skipped, see above; run nx os switch again\e[0m\n'
          fi
        '')
      ];
    };
  };
}
