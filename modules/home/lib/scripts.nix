{
  config,
  lib,
  pkgs,
  inputs,
  ...
}:
let
  homeDir = config.home.homeDirectory;
  mkRelativePath = lib.nx.mkRelativePath inputs.self homeDir;
  inherit (inputs.home-manager.lib) hm;
  nixPath = "${homeDir}/nx";

  collectFiles =
    dir:
    let
      entries = builtins.readDir dir;
    in
    lib.concatMap (
      name:
      let
        path = dir + "/${name}";
      in
      if entries.${name} == "directory" then
        if name == "completions" then [ ] else collectFiles path
      else if name == ".gitkeep" then
        [ ]
      else
        [ { inherit name path; } ]
    ) (lib.attrNames entries);

  collectCompletions =
    dir:
    let
      completionsDir = dir + "/completions";
    in
    lib.optionals (builtins.pathExists completionsDir) (collectFiles completionsDir);

  makeFallbackFiles =
    type: files:
    lib.listToAttrs (
      map (file: {
        name = ".nx/fallback/${type}/${file.name}";
        value.source = file.path;
      }) files
    );

  scriptDirs =
    type:
    lib.reverseList (
      lib.concatLists (
        lib.mapAttrsToList (
          _: cfg: lib.optional (cfg.${type} != null) (mkRelativePath cfg.${type})
        ) config.home.scripts
      )
    );

  completionDirs = lib.reverseList (
    lib.concatLists (
      lib.mapAttrsToList (
        _: cfg:
        lib.optional (cfg.fish != null && builtins.pathExists (cfg.fish + "/completions")) (
          (mkRelativePath cfg.fish) + "/completions"
        )
      ) config.home.scripts
    )
  );

  fallbackBins = lib.concatLists (
    lib.mapAttrsToList (
      _: cfg: lib.optionals (cfg.fallback && cfg.bin != null) (collectFiles cfg.bin)
    ) config.home.scripts
  );
  fallbackBinDir = "${homeDir}/.nx/fallback/bin";

  manifestText = paths: lib.concatStringsSep "\n" paths + "\n";
  nxBinPath = "${nixPath}/tools/nx/bin/core/nx-bin";
in
{
  options.home.scripts = lib.mkOption {
    type = lib.types.attrsOf (
      lib.types.submodule {
        options = {
          bin = lib.mkOption {
            type = lib.types.nullOr lib.types.path;
            default = null;
          };
          fish = lib.mkOption {
            type = lib.types.nullOr lib.types.path;
            default = null;
          };
          fallback = lib.mkOption {
            type = lib.types.bool;
            default = true;
          };
        };
      }
    );
    default = { };
  };

  config = {
    home.file = lib.mkMerge (
      [
        {
          ".nx/manifest/bin" = {
            text = manifestText (scriptDirs "bin");
          };
          ".nx/manifest/fish" = {
            text = manifestText (scriptDirs "fish");
          };
          ".nx/manifest/fish-completions" = {
            text = manifestText completionDirs;
          };
        }
        (lib.mkIf (fallbackBins != [ ]) {
          ".nx/fallback/bin" = {
            source = pkgs.linkFarm "nx-fallback-bin" fallbackBins;
          };
        })
      ]
      ++ lib.concatLists (
        lib.mapAttrsToList (
          _: cfg:
          lib.optionals cfg.fallback [
            (lib.mkIf (cfg.fish != null) (makeFallbackFiles "fish" (collectFiles cfg.fish)))
            (lib.mkIf (cfg.fish != null) (makeFallbackFiles "fish/completions" (collectCompletions cfg.fish)))
          ]
        ) config.home.scripts
      )
    );

    home.sessionPath = lib.mkMerge [
      (lib.mkBefore [ "${homeDir}/.nx/bin" ])
      (lib.mkAfter [ "${homeDir}/.nx/fallback/bin" ])
    ];

    programs.fish.shellInit = ''
      set --append fish_function_path $HOME/.nx/fish $HOME/.nx/fallback/fish
      set --append fish_complete_path $HOME/.nx/fish/completions $HOME/.nx/fallback/fish/completions
    '';

    home.activation.unlinkNxFallbackBinFiles = hm.dag.entryBefore [ "checkLinkTargets" ] ''
      if [[ -d ${lib.escapeShellArg fallbackBinDir} && ! -L ${lib.escapeShellArg fallbackBinDir} ]]; then
        run ${pkgs.findutils}/bin/find ${lib.escapeShellArg fallbackBinDir} -maxdepth 1 -type l -lname '*-home-manager-files/*' -delete
        run rmdir ${lib.escapeShellArg fallbackBinDir}
      fi
    '';

    home.activation.refreshNxBin = hm.dag.entryAfter [ "writeBoundary" ] ''
      $DRY_RUN_CMD ${pkgs.fish}/bin/fish --no-config "${nxBinPath}" refresh
    '';
  };
}
