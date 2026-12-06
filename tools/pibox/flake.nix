{
  description = "pi coding agent sandboxed in an isolated OrbStack NixOS machine";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    {
      nixosConfigurations.pibox = nixpkgs.lib.nixosSystem {
        modules = [ ./machine/configuration.nix ];
      };
    };
}
