{ lib, ... }:
{
  crateSource =
    root: exclude:
    lib.cleanSourceWith {
      src = root;
      filter =
        path: type:
        let
          relative = lib.removePrefix (toString root + "/") (toString path);
          top = builtins.head (lib.splitString "/" relative);
        in
        relative != "default.nix" && !(builtins.elem top exclude) && lib.cleanSourceFilter path type;
    };
}
