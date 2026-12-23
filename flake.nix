{
  description = "EcmaXp's nx";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
    nixpkgs-unstable.url = "github:NixOS/nixpkgs/nixos-unstable";
    home-manager.url = "github:nix-community/home-manager/release-26.05";
    home-manager.inputs.nixpkgs.follows = "nixpkgs";
    darwin.url = "github:LnL7/nix-darwin/nix-darwin-26.05";
    darwin.inputs.nixpkgs.follows = "nixpkgs";
    snowfall-lib.url = "github:snowfallorg/lib";
    snowfall-lib.inputs.nixpkgs.follows = "nixpkgs";
    system-manager.url = "github:numtide/system-manager/release-26.05";
    system-manager.inputs.nixpkgs.follows = "nixpkgs";
    nix-index-database.url = "github:nix-community/nix-index-database";
    nix-index-database.inputs.nixpkgs.follows = "nixpkgs";
    agenix.url = "github:ryantm/agenix";
    agenix.inputs.nixpkgs.follows = "nixpkgs";
    rex.url = "https://pkgs.superlogical.com/rex/nix/preview.tar.gz";
    rex.inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    inputs:
    let
      mkFlake =
        args:
        let
          outputs = inputs.snowfall-lib.mkFlake args;
        in
        outputs
        // {
          lib = outputs.lib // {
            nxCheck = import ./lib/nx/check.nix inputs;
          };
        };
    in
    mkFlake {
      inputs = inputs // {
        home-manager = builtins.removeAttrs inputs.home-manager [ "legacyPackages" ];
      };
      src = toString ./.;

      snowfall.namespace = "nx";

      channels-config.allowUnfreePredicate = pkg: builtins.elem (inputs.nixpkgs.lib.getName pkg) [ ];

      systems.modules.darwin = with inputs; [
        nix-index-database.darwinModules.nix-index
        agenix.darwinModules.default
      ];

      systems.modules.nixos = with inputs; [
        nix-index-database.nixosModules.nix-index
        agenix.nixosModules.default
        rex.nixosModules.default
      ];

      homes.modules = with inputs; [
        nix-index-database.homeModules.nix-index
        agenix.homeManagerModules.default
        rex.homeManagerModules.default
      ];

      systemConfigs =
        let
          inherit (inputs.nixpkgs) lib;
          root = ./system-manager;
        in
        lib.concatMapAttrs (
          system: _:
          let
            systemManager = import ./modules/system-manager/patched.nix {
              inherit inputs;
              pkgs = inputs.nixpkgs.legacyPackages.${system};
            };
          in
          lib.mapAttrs (
            host: _:
            systemManager.lib.makeSystemConfig {
              modules = [
                ./modules/system-manager
                (root + "/${system}/${host}")
                { nixpkgs.hostPlatform = system; }
              ];
              specialArgs = { inherit inputs host; };
            }
          ) (builtins.readDir (root + "/${system}"))
        ) (builtins.readDir root);
    };
}
