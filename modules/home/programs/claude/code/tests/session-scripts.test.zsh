#!/usr/bin/env -S zsh -f

readonly code=${0:A:h:h}
readonly shell_env=$code/hooks/shell-env.sh
readonly session_end=$code/plugins/nx/hooks/session-end.sh
readonly session_id=0a1b2c3d-4e5f-6071-8293-a4b5c6d7e8f9
readonly other_session_id=f9e8d7c6-b5a4-9382-7160-5f4e3d2c1b0a
readonly escaped_bang='a\!b' doubly_escaped_bang='a\\!b' bare_bang='a!b'

same() {
  [[ $1 == "$2" ]] && return 0
  print -ru2 -- "  expected: $2"
  print -ru2 -- "  actual:   $1"
  return 1
}

present() {
  local entry
  for entry; do
    [[ -e $entry ]] && continue
    print -ru2 -- "  missing: $entry"
    return 1
  done
}

absent() {
  local entry
  for entry; do
    [[ -e $entry ]] || continue
    print -ru2 -- "  still there: $entry"
    return 1
  done
}

in_claude_code() {
  env -u CLAUDE_CODE_SESSION_ID CLAUDECODE=1 \
    zsh -f -c 'source $1; eval $2' shell-env $shell_env $1
}

outside_claude_code() {
  env -u CLAUDE_CODE_SESSION_ID -u CLAUDECODE \
    zsh -f -c 'source $1; eval $2' shell-env $shell_env $1
}

end_session() {
  local tree=$1 id=$2
  shift 2
  command jq -nc --arg id $id '{session_id: $id}' |
    env -u OP_CACHE_SESSION_KEY -u CLAUDE_CODE_TMPDIR \
      HOME=$tree/home CLAUDE_TMPDIR=$tree/tmp ZDOTDIR=$tree/zdotdir "$@" \
      $session_end
}

a_backslash_bang_in_double_quotes_loses_its_backslash() {
  same "$(in_claude_code "print -r -- \"$escaped_bang\"")" $bare_bang
}

a_double_backslash_bang_is_kept() {
  same "$(in_claude_code "print -r -- '$doubly_escaped_bang'")" $doubly_escaped_bang
}

a_backslash_bang_in_single_quotes_is_rewritten_too() {
  local -a here_document=( "cat <<'BODY'" $escaped_bang BODY )
  same "$(in_claude_code "print -r -- '$escaped_bang'")" $bare_bang &&
    same "$(in_claude_code ${(F)here_document})" $bare_bang
}

a_command_without_a_bang_runs_unchanged_and_keeps_its_status() {
  same "$(in_claude_code 'print -r -- "a\\b" $((6 * 7))')" 'a\b 42' || return 1
  in_claude_code false
  same $? 1
}

no_eval_override_outside_claude_code() {
  same "$(in_claude_code 'whence -w eval')" 'eval: function' &&
    same "$(outside_claude_code 'whence -w eval')" 'eval: builtin'
}

session_end_removes_the_env_and_key_of_its_session() {
  local env=$1/home/.claude/session-env key=$1/tmp/op-cache-key
  mkdir $env/{$session_id,$other_session_id}
  touch $env/{$session_id,$other_session_id}/hook-0.sh $key-{$session_id,$other_session_id}
  end_session $1 $session_id
  absent $env/$session_id $key-$session_id &&
    present $env/$other_session_id/hook-0.sh $key-$other_session_id
}

session_end_ignores_an_id_that_is_not_hexadecimal() {
  mkdir $1/home/.claude/victim
  touch $1/home/.claude/victim/kept
  local -a before=( $1/**/*(DN) )
  end_session $1 ../victim
  local -a after=( $1/**/*(DN) )
  same "$after" "$before" && present $1/home/.claude/victim/kept
}

session_end_does_not_read_the_users_zshenv() {
  print -r -- 'export OP_CACHE_SESSION_KEY=from-zshenv' >$1/zdotdir/.zshenv
  touch $1/tmp/op-inject-{a,b}.enc
  end_session $1 $session_id
  absent $1/tmp/op-inject-{a,b}.enc
}

session_end_keeps_a_cache_whose_key_the_caller_shares() {
  touch $1/tmp/op-inject-{a,b}.enc
  end_session $1 $session_id OP_CACHE_SESSION_KEY=shared
  present $1/tmp/op-inject-{a,b}.enc
}

readonly -a checks=(
  a_backslash_bang_in_double_quotes_loses_its_backslash
  a_double_backslash_bang_is_kept
  a_backslash_bang_in_single_quotes_is_rewritten_too
  a_command_without_a_bang_runs_unchanged_and_keeps_its_status
  no_eval_override_outside_claude_code
  session_end_removes_the_env_and_key_of_its_session
  session_end_ignores_an_id_that_is_not_hexadecimal
  session_end_does_not_read_the_users_zshenv
  session_end_keeps_a_cache_whose_key_the_caller_shares
)

failed=0
for check in $checks; do
  tree=$(mktemp -d) && [[ -d $tree ]] || exit 1
  mkdir -p $tree/{home/.claude/session-env,tmp,zdotdir}
  $check $tree || { print -ru2 -- "FAIL $check"; failed=1 }
  command rm -rf -- $tree
done

(( failed )) && exit 1
print -r -- "ok ($#checks checks)"
