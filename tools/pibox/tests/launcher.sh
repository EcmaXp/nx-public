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

mkdir -p "$home" "$workspace" "$stub"
printf '%s\n' '#!/bin/sh' 'echo "$*" >>"$ORB_CALLS"' 'exit 1' >"$stub/orb"
chmod +x "$stub/orb"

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

[ "$failures" -eq 0 ]
