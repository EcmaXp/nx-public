#!/usr/bin/env -S zsh -f

_nx_claude_session_prune() {
  _nx_claude_session_prune_session_env
  _nx_claude_session_prune_scratchpad_pointers
}

_nx_claude_session_prune_session_env() {
  local -a f=( ~/.claude/session-env/*/(setup|sessionstart|cwdchanged|filechanged)-hook-<->.sh(N.m+7) )
  (( $#f )) && command rm -f $f
  local -a d=( ~/.claude/session-env/*(N/m+7^F) )
  (( $#d )) && command rmdir $d 2>/dev/null
  return 0
}

_nx_claude_session_prune_scratchpad_pointers() {
  zmodload -F zsh/stat b:zstat 2>/dev/null || return 0
  local link
  local -a target gone=()
  for link in ${CLAUDE_TMPDIR:-${CLAUDE_CODE_TMPDIR:-/tmp/claude-$UID}}/scratchpad-*(N@); do
    zstat -A target +link -- $link 2>/dev/null || continue
    [[ -d ${target[1]:h} ]] || gone+=( $link )
  done
  (( $#gone )) && command rm -f -- $gone
  return 0
}

_nx_claude_session_prune
