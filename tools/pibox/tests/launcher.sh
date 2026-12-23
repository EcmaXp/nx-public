#!/usr/bin/env bash
# shellcheck disable=SC2016
set -uo pipefail

pibox="$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/.." && pwd -P)"
scratch="$(mktemp -d)" || exit 1
trap 'rm -rf "$scratch"' EXIT
home="$scratch/home"
workspace="$scratch/workspace"
stub="$scratch/stub"
failures=0

full="$scratch/full"
marker='pibox-stdin-marker'
mkdir -p "$home" "$workspace" "$stub" "$full"
printf '%s\n' '#!/bin/sh' 'echo "$*" >>"$ORB_CALLS"' 'exit 1' >"$stub/orb"
printf '%s\n' '#!/bin/sh' \
  'if grep -qF "$MARKER"; then echo "marker: $*"; else echo "$*"; fi >>"$ORB_CALLS"' \
  'case "$*" in' \
  '"list -q") echo pibox ;;' \
  '"config get machine.pibox.mounts") echo "$ORB_MOUNT" ;;' \
  '"config get machine.pibox.isolate_network") echo true ;;' \
  'esac' >"$full/orb"
printf '%s\n' '#!/bin/sh' 'exit 0' >"$full/ssh"
printf '%s\n' '#!/bin/sh' 'exit 1' >"$full/curl"
chmod +x "$stub/orb" "$full/orb" "$full/ssh" "$full/curl"

launch() {
  (cd "$1" && HOME="$home" PATH="$stub:$PATH" ORB_CALLS="$scratch/$2.calls" "$pibox/bin/pibox") 2>"$scratch/stderr"
}
refused() {
  local status=0
  launch "$1" refused || status=$?
  [ "$status" -eq 1 ] && grep -qF "pibox: refusing to mount $(cd "$1" && pwd -P): " "$scratch/stderr"
}
reaches_orb_list() {
  launch "$1" allowed
  [ "$(head -n 1 "$scratch/allowed.calls")" = "list -q" ] && ! grep -qF "refusing to mount" "$scratch/stderr"
}
no_refused_launch_called_orb() { [ ! -s "$scratch/refused.calls" ]; }
only_pi_reads_stdin() {
  (cd "$workspace" && echo "$marker" |
    HOME="$home" PATH="$full:$PATH" PIBOX_MACHINE=pibox ORB_CALLS="$scratch/full.calls" ORB_MOUNT="$(pwd -P):/workspace" MARKER="$marker" \
      "$pibox/bin/pibox" --mode rpc) 2>"$scratch/stderr"
  [ "$(grep -c '^marker: ' "$scratch/full.calls")" = 1 ] &&
    grep -qx 'marker: -m pibox -u agent -w /workspace pibox --mode rpc' "$scratch/full.calls"
}
models_give() { [ "$(jq -c -f "$pibox/lib/models.jq" <<<"$1")" = "$2" ]; }
models_fail() { ! jq -c -f "$pibox/lib/models.jq" <<<"$1" >/dev/null 2>&1; }

allowed() {
  local name=$1
  shift
  if "$@" >/dev/null 2>&1; then
    printf 'PASS  %-7s  %s\n' allowed "$name"
  else
    printf 'FAIL  %-7s  %s (got denied)\n' allowed "$name"
    failures=$((failures + 1))
  fi
}

echo "== mount"
allowed "the launcher refuses the pibox flake folder" refused "$pibox"
allowed "the launcher refuses a folder that contains the flake" refused "$pibox/../.."
allowed "the launcher refuses a folder inside the flake" refused "$pibox/machine"
allowed "the launcher refuses the home folder" refused "$home"
allowed "the launcher refuses the root folder" refused /
allowed "the launcher reaches orb list from a scratch folder" reaches_orb_list "$workspace"
allowed "no refused launch calls orb" no_refused_launch_called_orb
allowed "only pi reads the launcher's stdin" only_pi_reads_stdin

echo "== models"
tagged='[{"name":"qwen4:latest","show":{"capabilities":["completion","vision","tools","thinking"],"model_info":{"qwen4_moe.context_length":1048576}}},{"name":"embed:latest","show":{"capabilities":["embedding"],"model_info":{}}},{"name":"plain:7b","show":{"capabilities":["completion","tools"],"model_info":null}}]'
allowed "the model list keeps tool models, drops others, and maps their capabilities" models_give "$tagged" \
  '[{"id":"qwen4","contextWindow":1048576,"input":["text","image"],"reasoning":true},{"id":"plain:7b","input":["text"],"reasoning":false}]'
allowed "the model list refuses an empty tag list" models_fail '[]'
allowed "the model list refuses a reply that is not a list" models_fail '{}'
allowed "the model list refuses a list with no tool model" models_fail '[{"name":"embed","show":{"capabilities":["embedding"]}}]'

[ "$failures" -eq 0 ]
