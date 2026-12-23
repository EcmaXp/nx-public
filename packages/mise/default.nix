{ lib, pkgs, ... }:
let
  version = "2026.12.15";
  assets = {
    aarch64-darwin = {
      name = "macos-arm64";
      hash = "sha256-+qv5WYCnOUuXbgWcCfldM8wl6i9/iWlQ49gBA7yFIOQ=";
    };
    aarch64-linux = {
      name = "linux-arm64-musl";
      hash = "sha256-T9aafFFJXsl9JPMBCHwQHejlm2KJ9z2Ejc7Y/Ww8d7I=";
    };
    x86_64-linux = {
      name = "linux-x64-musl";
      hash = "sha256-h511u2zpP0hFyo/x4JI/iTDzjIC2IsVzjUckx66UaFQ=";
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
