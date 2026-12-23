{
  config,
  inputs,
  lib,
  pkgs,
  ...
}:
let
  inherit (inputs.home-manager.lib) hm;

  rexStatus = pkgs.writeShellApplication {
    name = "freehand-rex-status";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.jq
    ];
    text = ''
      report() {
        local pairs="state=$1:app=freehand"
        if [[ -n ''${2:-} ]]; then
          pairs+=":msg=$(printf '%s' "$2" | base64 -w0)"
        fi
        { printf '\e]7501;%s\a' "$pairs" >/dev/tty; } 2>/dev/null || true
      }

      input=$(cat) || exit 0
      fields=$(jq -r '
        .event // "",
        if .event == "pre_bash" then
          (.command // "" | split("\n") | map(select(test("\\S"))) | first // ""
            | gsub("[[:cntrl:]]"; " ") | sub("^\\s+"; "") | .[0:200])
        else
          "\(.status // "")\t\(.elapsed_s // 0 | floor)"
        end
      ' <<<"$input" 2>/dev/null) || exit 0
      { read -r event; IFS= read -r detail; } <<<"$fields" || true

      case $event in
        on_session_start) report idle ;;
        pre_bash) report working "$detail" ;;
        post_turn)
          IFS=$'\t' read -r status elapsed <<<"$detail" || true
          case $status in
            replied | "done") report "done" "Finished in ''${elapsed}s" ;;
            *) report error "Turn ended: $status" ;;
          esac
          ;;
      esac
      exit 0
    '';
  };

  hookCommand = {
    command = lib.getExe rexStatus;
    timeout_s = 5;
  };

  hooksFile = pkgs.writeText "freehand-hooks.json" (
    builtins.toJSON {
      on_session_start = [ hookCommand ];
      pre_bash = [ hookCommand ];
      post_turn = [ hookCommand ];
    }
  );

  installHooks = pkgs.writeShellApplication {
    name = "freehand-install-hooks";
    runtimeInputs = [
      pkgs.coreutils
      pkgs.jq
    ];
    text = ''
      cfg=''${FREEHAND_HOME:-$HOME/.freehand}/config.json
      mkdir -p "$(dirname "$cfg")"
      if [[ -e $cfg ]] && ! jq -e 'type == "object"' "$cfg" >/dev/null 2>&1; then
        echo "freehand: $cfg is not a JSON object, hooks not installed" >&2
        exit 0
      fi
      tmp=$(mktemp "$cfg.XXXXXX")
      trap 'rm -f "$tmp"' EXIT
      if [[ -e $cfg ]]; then
        jq --slurpfile hooks "$1" '.hooks = $hooks[0]' "$cfg" >"$tmp"
      else
        jq -n --slurpfile hooks "$1" '{hooks: $hooks[0]}' >"$tmp"
      fi
      mv "$tmp" "$cfg"
    '';
  };
in
lib.nx.gate config.nx.home.programs.freehand {
  home.activation = {
    freehandHooks = hm.dag.entryAfter [ "writeBoundary" ] ''
      run ${lib.getExe installHooks} ${hooksFile}
    '';
  };
}
