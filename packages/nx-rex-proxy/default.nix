{ pkgs, lib, ... }:
pkgs.buildGoModule {
  pname = "nx-rex-proxy";
  version = "0.1.0";

  src = lib.nx.crateSource ./. [ ];

  vendorHash = null;

  env.CGO_ENABLED = "0";

  __darwinAllowLocalNetworking = true;

  meta = {
    description = "Reverse proxy that lets Tailscale Serve reach the Rex server's Unix socket for the node owner only";
    platforms = lib.platforms.darwin;
    mainProgram = "nx-rex-proxy";
  };
}
