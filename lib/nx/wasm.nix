{ lib, ... }:
{
  rustWasm =
    pkgs:
    {
      pname,
      treeSitter ? false,
      tests ? [ ],
      replay ? false,
      root ? null,
      twin ? null,
    }:
    crate:
    let
      inherit (pkgs.rustc) llvmPackages;
      inherit (pkgs.rustPlatform.cargoCheckHook) rustcTargetSpec setEnv;
      inherit (pkgs.rustPlatform.cargoInstallHook) targetSubdirectory;

      stableTop = pkgs.stdenv.buildPlatform.isLinux;
      target = "wasm32-unknown-unknown";
      targetVariable = lib.replaceStrings [ "-" ] [ "_" ] target;
      crateName = lib.replaceStrings [ "-" ] [ "_" ] pname;
      commandVariable = "${lib.toUpper crateName}_CMD";
      builtModule = "target/${target}/release/${crateName}.wasm";
      installedModule = "$out/share/${pname}/hook.v1.wasm";

      treeSitterToolchain = ''
        headers=("$vendor"/tree-sitter-language-*/wasm/include)
        if [ "''${#headers[@]}" -ne 1 ] || [ ! -d "''${headers[0]}" ]; then
          echo "${pname}: expected exactly one tree-sitter-language-*/wasm/include in $vendor, found: ''${headers[*]}" >&2
          exit 1
        fi
        export CC_${targetVariable}=${llvmPackages.clang-unwrapped}/bin/clang
        export AR_${targetVariable}=${llvmPackages.llvm}/bin/llvm-ar
        export CFLAGS_${targetVariable}="-isystem ''${headers[0]} -include ${./wasm/libc.h}${
          lib.optionalString (!stableTop) " -ffile-prefix-map=$vendor=/vendor"
        }"
      '';

      testAgainstModule = name: ''
        testFlags=("''${flags[@]}" "--test" ${lib.escapeShellArg name})
        concatTo testFlags checkFlags checkFlagsArray
        echoCmd '${pname} wasm test flags' "''${testFlags[@]}"
        ${setEnv} ${lib.optionalString replay ''node wasm/run.mjs "${builtModule}" replay ''}cargo test "''${testFlags[@]}"
      '';

      pairedFiles = [ "src/wasm/shim.rs" ];
      pairedPins = [
        "tree-sitter"
        "tree-sitter-bash"
        "tree-sitter-language"
      ];
      paired = root != null && twin != null;
      twinName = baseNameOf twin;
      pinsOf = dir: (lib.importTOML (dir + "/Cargo.toml")).dependencies;
      differingFiles = lib.filter (
        name: builtins.readFile (root + "/${name}") != builtins.readFile (twin + "/${name}")
      ) pairedFiles;
      differingPins = lib.filter (
        name: ((pinsOf root).${name} or null) != ((pinsOf twin).${name} or null)
      ) pairedPins;

      wasm = {
        nativeBuildInputs = [ llvmPackages.lld ];
        nativeCheckInputs = [ pkgs.nodejs ];
        nativeInstallCheckInputs = [ pkgs.nodejs ];

        postBuild = ''
          (
            vendor=${if stableTop then ''"$NIX_BUILD_TOP/$(stripHash "$cargoDeps")"'' else ''"$cargoDeps"''}
            ${lib.optionalString treeSitter treeSitterToolchain}
            unset CARGO_PROFILE_RELEASE_STRIP
            export CARGO_TARGET_${lib.toUpper targetVariable}_RUSTFLAGS="${lib.optionalString stableTop "--remap-path-prefix=$NIX_BUILD_TOP=/build "}--remap-path-prefix=$vendor=/vendor"
            cargo rustc --lib --release --offline -j "$NIX_BUILD_CORES" \
              --target ${target} --crate-type cdylib
          )
        '';

        postCheck = lib.optionalString (tests != [ ]) ''
          (
            flags=("-j" "$NIX_BUILD_CORES")
            if [ "$cargoCheckType" != "debug" ]; then
              flags+=("--profile" "$cargoCheckType")
            fi
            if [ -n "''${cargoCheckNoDefaultFeatures-}" ]; then
              flags+=("--no-default-features")
            fi
            if [ -n "''${cargoCheckFeatures-}" ]; then
              flags+=("--features=$(concatStringsSep "," cargoCheckFeatures)")
            fi
            flags+=("--target" "${rustcTargetSpec}" "--offline")
            export ${commandVariable}="node $PWD/wasm/run.mjs $PWD/${builtModule}"
            export NX_WASM_NATIVE="$PWD/target/${targetSubdirectory}/$cargoCheckType/${pname}"
            if [ ! -x "$NX_WASM_NATIVE" ]; then
              echo "${pname}: the wasm test pass found no native binary at $NX_WASM_NATIVE" >&2
              exit 1
            fi
            ${lib.concatMapStrings testAgainstModule tests}
          )
        '';

        postInstall = ''
          install -Dm644 ${builtModule} "${installedModule}"
        '';

        doInstallCheck = true;
        installCheckPhase = ''
          runHook preInstallCheck
          node wasm/run.mjs "${installedModule}" check "$out/bin/${pname}"
          runHook postInstallCheck
        '';
      };

      prependedLists = lib.genAttrs [
        "nativeBuildInputs"
        "nativeCheckInputs"
        "nativeInstallCheckInputs"
      ] (name: wasm.${name} ++ (crate.${name} or [ ]));
      prependedScripts = lib.genAttrs [
        "postBuild"
        "postCheck"
        "postInstall"
      ] (name: wasm.${name} + (crate.${name} or ""));
    in
    assert lib.assertMsg (
      !(crate ? doInstallCheck) && !(crate ? installCheckPhase)
    ) "${pname}: rustWasm owns doInstallCheck and installCheckPhase, so the crate must set neither";
    assert lib.assertMsg (!paired || differingFiles == [ ])
      "${pname}: ${lib.concatStringsSep ", " differingFiles} differs from the copy in ${twinName} (bump-both rule)";
    assert lib.assertMsg (!paired || differingPins == [ ])
      "${pname}: the ${lib.concatStringsSep ", " differingPins} pin in Cargo.toml differs from the one in ${twinName}";
    crate
    // wasm
    // prependedLists
    // prependedScripts
    // {
      passthru = (crate.passthru or { }) // {
        nxWasm = {
          inherit builtModule;
          build = wasm.postBuild;
          after = crate.postBuild or "";
        };
      };
    };
}
