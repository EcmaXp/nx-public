{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.nx.darwin.programs.claude.code;
  managedRoot = "/Library/Application Support/ClaudeCode";
  dropIns = lib.optionalAttrs (builtins.pathExists ./managed-settings.d) (
    lib.filterAttrs (name: type: type == "regular" && lib.hasSuffix ".json" name) (
      builtins.readDir ./managed-settings.d
    )
  );
  validated = name: path: pkgs.writeText name (builtins.toJSON (lib.importJSON path));
  managedSettings = pkgs.linkFarm "claude-code-managed-settings" (
    lib.optional (builtins.pathExists ./managed-settings.json) {
      name = "managed-settings.json";
      path = validated "managed-settings.json" ./managed-settings.json;
    }
    ++ lib.mapAttrsToList (name: _: {
      name = "managed-settings.d/${name}";
      path = validated name ./managed-settings.d/${name};
    }) dropIns
  );
  pluginSettings = pkgs.linkFarm "claude-code-plugin-settings" [
    {
      name = "managed-settings.json";
      path = pkgs.writeText "managed-settings.json" (
        builtins.toJSON (
          lib.importJSON ./managed-settings.json // lib.importJSON ./managed-settings.d/10-plugins.json
        )
      );
    }
  ];
  source =
    if !cfg.enable then
      ""
    else if cfg.pluginOnly then
      "${pluginSettings}"
    else
      "${managedSettings}";
  localDropIns = lib.optionalAttrs (cfg.enable && !cfg.pluginOnly) cfg.localDropIns;
  defineInstallLocal = lib.optionalString (localDropIns != { }) ''
    install_local() {
      if ${lib.getExe pkgs.jq} -e 'type == "object"' "$2" >/dev/null 2>&1; then
        install -o root -g wheel -m 0644 "$2" "$root/managed-settings.d/$1.tmp"
        mv -f "$root/managed-settings.d/$1.tmp" "$root/managed-settings.d/$1"
      else
        echo "claude-code: $2 is missing or not a JSON object, keeping the installed $1" >&2
      fi
    }
  '';
  installLocalDropIns = lib.concatStrings (
    lib.mapAttrsToList (name: path: ''
      install_local ${lib.escapeShellArg name} ${lib.escapeShellArg path}
    '') localDropIns
  );
  keepLocalDropIns = lib.concatStrings (
    lib.mapAttrsToList (name: _: ''
      if [ "$rel" = ${lib.escapeShellArg "managed-settings.d/${name}"} ]; then continue; fi
    '') localDropIns
  );
in
{
  system.activationScripts.postActivation.text = ''
    (
      root=${lib.escapeShellArg managedRoot}
      src=${lib.escapeShellArg source}
      ${defineInstallLocal}
      if [ -n "$src" ]; then
        install -d -o root -g wheel -m 0755 "$root" "$root/managed-settings.d"
        for part in "$src"/managed-settings.json "$src"/managed-settings.d/*.json; do
          [ -e "$part" ] || continue
          rel=''${part#"$src"/}
          install -o root -g wheel -m 0644 "$part" "$root/$rel.tmp"
          mv -f "$root/$rel.tmp" "$root/$rel"
        done
        ${installLocalDropIns}
      fi
      for stale in "$root"/managed-settings.json "$root"/managed-settings.d/*.json; do
        [ -e "$stale" ] || continue
        rel=''${stale#"$root"/}
        if [ -n "$src" ] && [ -e "$src/$rel" ]; then continue; fi
        ${keepLocalDropIns}
        rm -f "$stale"
      done
    )
  '';
}
