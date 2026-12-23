#!/usr/bin/env -S zsh -f

_nx_claude_session_start() {
  local -a fields=( "${(@f)$(command jq -r '.session_id, .transcript_path' 2>/dev/null)}" )
  local sid=$fields[1] transcript=$fields[2]
  [[ $sid == *[^0-9a-f-]* ]] && sid=
  _nx_claude_session_start_tmpdir
  _nx_claude_session_start_scratchpad_pointer "$sid" "$transcript"
  _nx_claude_session_start_op_cache_session_key "$sid"
}

_nx_claude_session_start_tmpdir() {
  local dir
  for dir in \
    /tmp/claude \
    /tmp/claude-$UID \
    ${CLAUDE_TMPDIR:-${CLAUDE_CODE_TMPDIR:-/tmp/claude-$UID}}
  do
    [[ -d $dir ]] || command mkdir $dir 2>/dev/null
  done
}

_nx_claude_session_start_scratchpad_pointer() {
  [[ -n $1 && $2 == /*/*.jsonl ]] || return 0
  local root=${CLAUDE_TMPDIR:-${CLAUDE_CODE_TMPDIR:-/tmp/claude-$UID}}
  command ln -sfn $root/${2:h:t}/$1/scratchpad $root/scratchpad-$1 2>/dev/null
  return 0
}

_nx_claude_session_start_op_cache_session_key() {
  [[ -n $1 ]] || return 0
  [[ -n $OP_CACHE_SESSION_KEY ]] && return 0
  local keyfile=${CLAUDE_TMPDIR:-${CLAUDE_CODE_TMPDIR:-/tmp/claude-$UID}}/op-cache-key-$1
  [[ -s $keyfile ]] && return
  ( umask 077; command openssl rand -hex 32 >$keyfile ) 2>/dev/null
}

_nx_claude_session_start
