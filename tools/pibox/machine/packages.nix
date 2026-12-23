{ pkgs, ... }:

{
  programs = {
    nix-ld = {
      enable = true;
    };
  };

  environment.systemPackages = [
    pkgs.cargo
    pkgs.curl
    pkgs.fd
    pkgs.gcc
    pkgs.git
    pkgs.gnumake
    pkgs.go
    pkgs.jq
    pkgs.mise
    pkgs.nodejs
    pkgs.pkg-config
    pkgs.python3
    pkgs.ripgrep
    pkgs.rustc
    pkgs.uv
  ];
}
