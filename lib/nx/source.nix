{ lib, ... }:
{
  crateSource =
    root: exclude:
    lib.cleanSourceWith {
      src = root;
      filter =
        path: type:
        let
          relative = lib.removePrefix (toString root + "/") (toString path);
          top = builtins.head (lib.splitString "/" relative);
        in
        relative != "default.nix" && !(builtins.elem top exclude) && lib.cleanSourceFilter path type;
    };

  # Only immutable Cargo dependencies may cross builds. Linux restores them
  # under its stable /build; Darwin points Cargo at the vendor store path.
  buildRustPackage =
    pkgs: root: args:
    let
      crate = removeAttrs args [
        "releaseSrc"
        "thinLto"
        "groupTests"
      ];
      stableTop = pkgs.stdenv.buildPlatform.isLinux;
      restoreGuard = if stableTop then ''[[ "$NIX_BUILD_TOP" = /build ]]'' else "true";
      pinVendor = lib.optionalString (!stableTop) ''
        sed -i -e 's|^directory = .*|directory = "'"$cargoDeps"'"|' \
          -e 's|^"rustflags" = \[ |"rustflags" = [ "--remap-path-prefix='"$cargoDeps"'=/vendor", |' \
          "$NIX_BUILD_TOP/.cargo/config.toml"
        export NIX_CFLAGS_COMPILE="''${NIX_CFLAGS_COMPILE-} -ffile-prefix-map=$cargoDeps=/vendor"
      '';
      wasm = crate.passthru.nxWasm or null;
      profile = lib.optionalAttrs (args.thinLto or false) {
        CARGO_PROFILE_RELEASE_LTO = "thin";
      };
      name = lib.replaceStrings [ "-" ] [ "_" ] crate.pname;
      inherit (pkgs.rustPlatform.cargoCheckHook) rustcTargetSpec setEnv;
      manifest = lib.importTOML (root + "/Cargo.toml");
      separateTests = (manifest.dev-dependencies or { }) != { };
      testFlags = lib.optionals (args.thinLto or false) [
        "--config"
        "profile.release.package.${crate.pname}.opt-level=0"
      ];
      compileTests = flags: ''
        ${setEnv} cargo test --no-run --offline --target ${rustcTargetSpec} \
          --profile "$cargoCheckType" -j "$NIX_BUILD_CORES"${
            lib.optionalString (flags != [ ]) " ${lib.escapeShellArgs flags}"
          }
      '';
      manifestFiles = [
        (root + "/Cargo.toml")
        (root + "/Cargo.lock")
      ];
      depInputs = builtins.intersectAttrs {
        cargoLock = null;
        buildInputs = null;
        nativeBuildInputs = null;
        buildFeatures = null;
        buildNoDefaultFeatures = null;
        buildType = null;
        RUSTFLAGS = null;
      } crate;
      deps = pkgs.rustPlatform.buildRustPackage (
        depInputs
        // {
          # NX_* values name private runtime helpers for the final crate.
          env = lib.filterAttrs (key: _: !(lib.hasPrefix "NX_" key)) (crate.env or { }) // profile;
          pname = "${crate.pname}-deps";
          inherit (crate) version;
          src = lib.fileset.toSource {
            inherit root;
            fileset = lib.fileset.unions manifestFiles;
          };
          postPatch = pinVendor + ''
            mkdir src
            touch src/lib.rs
          '';
          postBuild = (wasm.build or "") + lib.optionalString separateTests (compileTests [ ]);
          doCheck = false;
          installPhase = ''
            cargo clean --offline --profile "$cargoBuildType" -p ${lib.escapeShellArg crate.pname} \
              --target ${rustcTargetSpec} \
              ${lib.optionalString (wasm != null) ''
                --target wasm32-unknown-unknown
                # cargo rustc --crate-type can leave a cdylib fingerprint behind.
                find target/wasm32-unknown-unknown -type f \( -path '*/${crate.pname}-*/*' -o -name '*${name}*' \) -print -delete
              ''}
            # Reject an archive containing the placeholder library or its fingerprint.
            test -z "$(find target -type f \( -path '*/${crate.pname}-*/*' -o -name '*${name}*' \) -print -quit)"
            tar --sort=name --mtime=@1 --owner=0 --group=0 -cf - target |
              ${pkgs.zstd}/bin/zstd -1 -o "$out"
          '';
          dontFixup = true;
        }
      );
      restore = ''
        # The Cargo setup hook just copied vendor sources. Give every
        # restored dependency the same, newer timestamp.
        ${pinVendor}if ${restoreGuard}; then
          ${pkgs.zstd}/bin/zstd -dc ${deps} | tar -xf -${
            lib.optionalString (!stableTop) "\nchmod -R u+w target"
          }
          touch "$TMPDIR/deps-ready"
          find target -exec touch -r "$TMPDIR/deps-ready" {} +
        fi
      '';
      wasmCore = pkgs.rustPlatform.buildRustPackage (
        depInputs
        // {
          pname = "${crate.pname}-wasm";
          inherit (crate) version;
          src = lib.fileset.toSource {
            inherit root;
            fileset = lib.fileset.unions (
              manifestFiles
              ++ [
                (lib.fileset.maybeMissing (root + "/build.rs"))
                (lib.fileset.difference (root + "/src") (root + "/src/main.rs"))
              ]
            );
          };
          buildPhase = restore + wasm.build;
          doCheck = false;
          installPhase = "cp ${wasm.builtModule} $out";
          dontFixup = true;
        }
      );
      testCompiler = pkgs.writeShellScript "nx-test-rustc" ''
        for arg; do
          if [[ "$arg" == --test ]]; then
            exec "$@" -Copt-level=0 -Clto=thin
          fi
        done
        exec "$@"
      '';
      common =
        crate
        // lib.optionalAttrs (wasm != null) {
          postBuild = ''
            install -Dm644 ${wasmCore} ${wasm.builtModule}
          ''
          + wasm.after;
        }
        // lib.optionalAttrs (args.groupTests or false) {
          postPatch = (crate.postPatch or "") + ''
            test ! -e tests/all.rs
            for file in tests/*.rs; do
              test ! -e "$file.in"
              mv "$file" "$file.in"
              name=$(basename "$file" .rs)
              printf '#[path = "%s.rs.in"] mod %s;\n' "$name" "$name" >>tests/all.rs
            done
          '';
        }
        // {
          env =
            (crate.env or { })
            // profile
            // lib.optionalAttrs (!(args.thinLto or false)) {
              RUSTC_WRAPPER = testCompiler;
            };
          stripAllList = [ "bin" ];
          disallowedReferences =
            (crate.disallowedReferences or [ ])
            ++ [ deps ]
            ++ lib.optional (wasm != null) wasmCore
            ++ lib.optional (!stableTop) deps.cargoDeps;
          passthru =
            (removeAttrs (crate.passthru or { }) [ "nxWasm" ])
            // {
              cargoArtifacts = deps;
            }
            // lib.optionalAttrs (wasm != null) { inherit wasmCore; };
        };
      production = pkgs.rustPlatform.buildRustPackage (
        common
        // {
          src = args.releaseSrc;
          doCheck = false;
          preBuild = restore;
        }
      );
      testResult = pkgs.rustPlatform.buildRustPackage (
        common
        // {
          pname = "${crate.pname}-tests";
          dontBuild = true;
          preCheck = restore + ''
            export CARGO_PROFILE_RELEASE_STRIP=false
          '';
          cargoTestFlags = (crate.cargoTestFlags or [ ]) ++ testFlags;
          installPhase = "touch $out";
          dontFixup = true;
        }
      );
    in
    if args ? releaseSrc then
      pkgs.runCommand "${crate.pname}-${crate.version}"
        {
          inherit (crate) pname version meta;
          passthru = common.passthru // {
            inherit production testResult;
          };
          disallowedReferences = [
            deps
            testResult
            production
          ];
        }
        ''
          test -f ${testResult}
          mkdir -p "$out"
          cp -r ${production}/. "$out/"
          "$out/bin/${crate.pname}" --help >/dev/null
        ''
    else
      pkgs.rustPlatform.buildRustPackage (
        common
        // {
          cargoTestFlags = (crate.cargoTestFlags or [ ]) ++ testFlags;
          preBuild =
            restore
            + (crate.preBuild or "")
            + lib.optionalString (!separateTests) ''
              if [[ -n "''${doCheck-}" ]]; then
                cargoBuildFlags+=(--bins --tests)
              fi
            ''
            + lib.optionalString separateTests ''
              if [[ -n "''${doCheck-}" ${lib.optionalString stableTop ''&& "$NIX_BUILD_TOP" = /build ''}&& "$NIX_BUILD_CORES" -gt 1 ]]; then
                cp -a --reflink=auto target parallel-target
                buildCores=$NIX_BUILD_CORES
                parallelCores=${if !(args.thinLto or false) then "$((buildCores - 1))" else "1"}
                (
                  export CARGO_TARGET_DIR="$PWD/parallel-target"
                  export "CARGO_PROFILE_''${cargoBuildType@U}_STRIP"=false
                  NIX_BUILD_CORES=$parallelCores
                  ${compileTests testFlags}
                ) &
                parallelCompiler=$!
                NIX_BUILD_CORES=$((buildCores - parallelCores))
              fi
            '';
          postBuild =
            lib.optionalString separateTests ''
              if [[ -n "''${parallelCompiler-}" ]]; then
                wait "$parallelCompiler"
                NIX_BUILD_CORES=$buildCores
                export CARGO_TARGET_DIR="$PWD/parallel-target"
              fi
            ''
            + (common.postBuild or "");
        }
      );
}
