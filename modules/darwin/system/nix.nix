{
  inputs,
  lib,
  pkgs,
  ...
}:
let
  flattenInputs =
    prefix: flakeInputs:
    lib.concatMapAttrs (
      name: input:
      { "${prefix}${name}" = input.outPath; } // flattenInputs "${prefix}${name}-" (input.inputs or { })
    ) (removeAttrs flakeInputs [ "self" ]);
in
{
  system.stateVersion = lib.mkDefault 5; # Did you read the document?
  system.configurationRevision = inputs.self.rev or inputs.self.dirtyRev or null;

  environment.etc = {
    "nx/flake-inputs" = {
      source = pkgs.linkFarm "flake-inputs" (flattenInputs "" inputs);
    };
  };

  nix = {
    enable = true;
    extraOptions = (
      if pkgs.stdenv.hostPlatform.system == "aarch64-darwin" then
        "extra-platforms = x86_64-darwin"
      else
        null
    );

    gc = {
      automatic = true;
      interval = [
        {
          Hour = 9;
          Minute = 0;
        }
      ]; # = 9:00 KST
      options = "--delete-older-than 30d";
    };

    optimise = {
      automatic = true;
      interval = [
        {
          Hour = 18;
          Minute = 0;
        }
      ]; # = 18:00 KST
    };
  };
}
