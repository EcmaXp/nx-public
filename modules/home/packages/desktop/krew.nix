{
  config,
  lib,
  pkgs,
  ...
}:
let
  krewRoot = "${config.home.homeDirectory}/.krew";
  krewStamp = "${config.xdg.stateHome}/nx/krewfile";
  indexes = {
    default = "https://github.com/kubernetes-sigs/krew-index.git";
  };
  plugins = [
    "ai"
    "kluster-capacity"
    "konfig"
    "krew"
    "minio"
    "neat"
    "node-shell"
    "rook-ceph"
    "sniff"
    "view-secret"
  ];
  stamp = builtins.hashString "sha256" (builtins.toJSON { inherit plugins indexes; });
  addIndexes = lib.concatStrings (
    lib.mapAttrsToList (name: url: ''
      if ! grep -qxF ${lib.escapeShellArg name} <<<"$krewIndexes"; then
        run krew index add ${lib.escapeShellArg name} ${lib.escapeShellArg url} || krewOk=0
      fi
    '') indexes
  );
in
lib.nx.gate config.nx.home.packages.desktop {
  home = {
    sessionVariables = {
      KREW_ROOT = krewRoot;
    };
    sessionPath = [ "${krewRoot}/bin" ];
    activation = {
      krew = lib.hm.dag.entryAfter [ "linkGeneration" ] ''
        if [[ "$(cat ${lib.escapeShellArg krewStamp} 2>/dev/null || true)" != ${stamp} ]]; then
          (
            export KREW_ROOT=${lib.escapeShellArg krewRoot}
            export PATH=${
              lib.makeBinPath [
                pkgs.git
                pkgs.krew
              ]
            }:$PATH
            krewOk=1
            krewIndexes=$(krew index list | tail -n +2 | cut -d ' ' -f 1) || krewOk=0
            ${addIndexes}
            krewInstalled=$(krew list) || krewOk=0
            krewMissing=()
            for plugin in ${lib.escapeShellArgs plugins}; do
              grep -qxF "$plugin" <<<"$krewInstalled" || krewMissing+=("$plugin")
            done
            if (( ''${#krewMissing[@]} )); then
              run krew install "''${krewMissing[@]}" || krewOk=0
            fi
            if (( krewOk )); then
              run mkdir -p ${lib.escapeShellArg (dirOf krewStamp)}
              if [[ ! -v DRY_RUN ]]; then
                echo ${stamp} > ${lib.escapeShellArg krewStamp}
              fi
            else
              warnEcho "krew: plugin sync failed, retrying on the next switch"
            fi
          )
        fi
      '';
    };
  };
}
