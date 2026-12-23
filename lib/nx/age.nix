{ ... }:
{
  agePlugins = pkgs: [
    pkgs.nx.age-plugin-op
    pkgs.age-plugin-se
    pkgs.age-plugin-yubikey
  ];
}
