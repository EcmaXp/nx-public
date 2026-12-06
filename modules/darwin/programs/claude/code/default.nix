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
  source = if cfg.enable then "${managedSettings}" else "";
in
{
  system.activationScripts.postActivation.text = ''
    (
      root=${lib.escapeShellArg managedRoot}
      src=${lib.escapeShellArg source}
      if [ -n "$src" ]; then
        install -d -o root -g wheel -m 0755 "$root" "$root/managed-settings.d"
        for part in "$src"/managed-settings.json "$src"/managed-settings.d/*.json; do
          [ -e "$part" ] || continue
          rel=''${part#"$src"/}
          install -o root -g wheel -m 0644 "$part" "$root/$rel.tmp"
          mv -f "$root/$rel.tmp" "$root/$rel"
        done
      fi
      for stale in "$root"/managed-settings.json "$root"/managed-settings.d/*.json; do
        [ -e "$stale" ] || continue
        rel=''${stale#"$root"/}
        if [ -n "$src" ] && [ -e "$src/$rel" ]; then continue; fi
        rm -f "$stale"
      done
    )
  '';
}
