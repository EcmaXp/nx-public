{ self, nixpkgs, ... }:
let
  inherit (nixpkgs) lib;
  manifest =
    system: data:
    let
      channel = self.pkgs.${system} or self.pkgs.${builtins.head (builtins.attrNames self.pkgs)};
    in
    channel.nixpkgs.writeText "nx-check.json" (builtins.toJSON data);

  targets =
    output: dir: suffix:
    let
      path = lib.splitString "." suffix;
      quote = if output == "homeConfigurations" then builtins.toJSON else lib.id;
      platforms = builtins.attrNames (builtins.readDir dir);
      classify =
        name:
        let
          matches = builtins.filter (s: builtins.pathExists (dir + "/${s}/${name}/default.nix")) platforms;
        in
        if builtins.length matches == 1 then builtins.head matches else output;
    in
    lib.mapAttrsToList (name: cfg: {
      platform = classify name;
      name = "${output}.${quote name}.${suffix}.drvPath";
      value = builtins.unsafeDiscardOutputDependency (lib.getAttrFromPath path cfg).drvPath;
    }) self.${output};

  grouped = builtins.groupBy (t: t.platform) (
    targets "darwinConfigurations" ../../systems "system"
    ++ targets "nixosConfigurations" ../../systems "config.system.build.toplevel"
    ++ targets "homeConfigurations" ../../homes "activationPackage"
  );
  rows = builtins.mapAttrs (_: builtins.listToAttrs) grouped;
in
{
  names = builtins.mapAttrs (_: builtins.attrNames) rows;
  eval = builtins.mapAttrs manifest rows;
  build = builtins.mapAttrs (
    system: _:
    let
      packages = self.packages.${system};
      checks = self.checks.${system};
      selected = lib.filterAttrs (
        name: _: name == "system-manager-src" || lib.hasPrefix "nx-" name
      ) packages;
      resolve = builtins.mapAttrs (
        _: drv:
        if (drv.outputs or [ ]) == [ "out" ] && (drv.meta.outputsToInstall or [ "out" ]) == [ "out" ] then
          builtins.unsafeDiscardOutputDependency drv.drvPath
        else
          null
      );
    in
    manifest system {
      packages = builtins.attrNames packages;
      checks = builtins.attrNames checks;
      paths.packages = resolve selected;
      paths.checks = resolve checks;
    }
  ) self.pkgs;
}
