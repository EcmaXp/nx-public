{ channels, ... }:
final: prev: {
  bend2 = channels.nixpkgs-unstable.bend2.overrideAttrs (old: {
    makeWrapperArgs =
      old.makeWrapperArgs
      ++ prev.lib.optionals prev.stdenv.hostPlatform.isDarwin [
        "--set"
        "NIX_CC_WRAPPER_TARGET_HOST_${channels.nixpkgs-unstable.llvmPackages.clang.suffixSalt}"
        "1"
      ];
  });
}
