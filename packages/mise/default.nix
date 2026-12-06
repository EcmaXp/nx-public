{ lib, pkgs, ... }:
let
  version = "2026.12.2";
  assets = {
    aarch64-darwin = {
      name = "macos-arm64";
      hash = "sha256-sk1Y6hnc64XBmEfG6p/Il34hX38zsFA2iBcD+1CTcPk=";
    };
    aarch64-linux = {
      name = "linux-arm64-musl";
      hash = "sha256-L1whpr0JeAhxCmhpZJWauVFwV1GOFNUx4xm88X4jCCE=";
    };
    x86_64-linux = {
      name = "linux-x64-musl";
      hash = "sha256-j88rI5fJsBw9Hr06+TzR7vEA9A0Z2NDEo8PjyA3nmhA=";
    };
  };
  asset = assets.${pkgs.stdenv.hostPlatform.system};
in
pkgs.stdenvNoCC.mkDerivation {
  pname = "mise";
  inherit version;

  src = pkgs.fetchurl {
    url = "https://github.com/jdx/mise/releases/download/v${version}/mise-v${version}-${asset.name}.tar.gz";
    inherit (asset) hash;
  };

  # Stripping invalidates the ad-hoc code signature Apple's loader requires.
  dontStrip = true;

  installPhase = ''
    runHook preInstall
    mkdir -p $out
    cp -r bin man share $out/
    runHook postInstall
  '';

  meta = {
    description = "Dev tools, env vars, and tasks in one CLI";
    homepage = "https://github.com/jdx/mise";
    license = lib.licenses.mit;
    mainProgram = "mise";
    platforms = lib.attrNames assets;
  };
}
