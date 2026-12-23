{ lib, pkgs, ... }:
let
  declared = [
    "/declared/one"
    "/declared/two"
  ];
  sync =
    declaredIds:
    lib.getExe (
      import ../../modules/darwin/system/spotlight-sync.nix {
        inherit lib pkgs declaredIds;
        exclusions = declared;
        brewUser = "fixture";
        masPath = "/var/empty";
      }
    );
  plistWith =
    exclusions:
    lib.escapeShellArg (
      builtins.toJSON {
        ConfigurationVolumeUUID = "fixture";
        Exclusions = exclusions;
      }
    );
  jq = lib.getExe pkgs.jq;
  stubs = lib.makeBinPath [
    (pkgs.writeShellScriptBin "mdutil" ''
      state=$(<"$fixture/indexing")
      case $1 in
      -s)
        case $state in
        enabled | disabled) printf '%s:\n\tIndexing %s. \n' "$2" "$state" ;;
        *) printf '%s\n' "$state" ;;
        esac
        ;;
      -i)
        case $2 in
        on) echo enabled ;;
        off) echo disabled ;;
        esac >"$fixture/indexing"
        ;;
      esac
    '')
    (pkgs.writeShellScriptBin "plutil" ''
      case "$1 $2" in
      "-lint -s") ${jq} -e . "$3" >/dev/null ;;
      "-extract Exclusions") ${jq} -ce .Exclusions "$6" ;;
      "-replace Exclusions") ${jq} --argjson v "$4" '.Exclusions=$v' "$7" >"$6" ;;
      *) exit 64 ;;
      esac
    '')
    (pkgs.writeShellScriptBin "killall" "exit 0")
    (pkgs.writeShellScriptBin "sudo" ''cat "$fixture/mas-list"'')
  ];
in
pkgs.runCommand "nx-spotlight-sync-check"
  {
    nativeBuildInputs = [ pkgs.jq ];
    meta.platforms = lib.platforms.darwin;
  }
  ''
    export fixture=$TMPDIR/fixture
    export NX_SPOTLIGHT_VOLUME=$fixture/volume
    export NX_SPOTLIGHT_APPS=$fixture/apps
    export PATH=$PATH:${stubs}

    plist=$NX_SPOTLIGHT_VOLUME/.Spotlight-V100/VolumeConfiguration.plist
    receipt=$NX_SPOTLIGHT_APPS/Fixture.app/Contents/_MASReceipt/receipt
    matching=${plistWith (lib.reverseList declared)}
    stale=${plistWith [ "/stale" ]}
    rewritten=${plistWith declared}
    withoutMasApps=${sync ""}
    withMasApps=${sync "1\n2"}

    arrange() {
      rm -rf "$fixture"
      mkdir -p "''${plist%/*}" "''${receipt%/*}"
      touch "$receipt"
      echo '1  Fixture  (1.0)' >"$fixture/mas-list"
      echo "$1" >"$fixture/indexing"
      [[ -z $2 ]] || echo "$2" >"$plist"
    }

    fails() {
      echo "FAIL ''${sentence//_/ }: $*" >&2
      cat "$TMPDIR/output" >&2
      exit 1
    }

    exits() {
      local expected=$1 status=0
      shift
      "$@" >"$TMPDIR/output" 2>&1 || status=$?
      [[ $status == "$expected" ]] || fails "exit $status, expected $expected"
    }

    plist_is() {
      [[ $(<"$plist") == "$1" ]] || fails "plist is $(<"$plist")"
    }

    indexing_is() {
      [[ $(<"$fixture/indexing") == "$1" ]] || fails "indexing is $(<"$fixture/indexing")"
    }

    an_unknown_indexing_state_stops_before_the_plist_is_read() {
      arrange 'Error: unable to perform operation.' "$stale"
      exits 1 "$withoutMasApps"
      plist_is "$stale"
    }

    matching_exclusions_leave_the_plist_untouched_and_succeed() {
      arrange enabled "$matching"
      exits 0 "$withoutMasApps"
      plist_is "$matching"
    }

    different_exclusions_are_rewritten_to_the_declared_set() {
      arrange enabled "$stale"
      exits 0 "$withoutMasApps"
      [[ $(jq -c . "$plist") == "$rewritten" ]] || fails "plist is $(<"$plist")"
    }

    a_missing_plist_stops_with_indexing_unchanged() {
      arrange disabled ""
      exits 1 "$withoutMasApps"
      indexing_is disabled
    }

    indexing_that_was_just_enabled_skips_brew_bundle() {
      arrange disabled "$matching"
      exits 1 "$withMasApps"
      indexing_is enabled
    }

    a_complete_mas_list_lets_brew_bundle_run() {
      arrange enabled "$matching"
      exits 0 "$withMasApps"
    }

    for sentence in \
      an_unknown_indexing_state_stops_before_the_plist_is_read \
      matching_exclusions_leave_the_plist_untouched_and_succeed \
      different_exclusions_are_rewritten_to_the_declared_set \
      a_missing_plist_stops_with_indexing_unchanged \
      indexing_that_was_just_enabled_skips_brew_bundle \
      a_complete_mas_list_lets_brew_bundle_run; do
      "$sentence"
      echo "ok ''${sentence//_/ }"
    done

    touch "$out"
  ''
