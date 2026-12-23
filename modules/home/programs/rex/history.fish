if set -q REX_BLOCK; and not set -q CLAUDECODE
    set -l rex_id (string replace block: "" -- $REX_BLOCK)
    set -l history_dir $HOME/.local/state/nx/rex-history
    if status is-login; and test "$NX_REX_BLOCK_SHELL" != "$REX_BLOCK"
        if test -f $HOME/.cache/nx/agent/rex-blocks/$rex_id.json -o -f $history_dir/$rex_id.json
            function __nx_rex_restore --on-event fish_prompt
                functions --erase __nx_rex_restore
                nx-agents restore-block $REX_BLOCK
            end
        end
    end
    set -gx NX_REX_BLOCK_SHELL $REX_BLOCK
    test -d $history_dir; or command mkdir -p $history_dir
    set -g __nx_rex_returned $history_dir/$rex_id.returned
    set -g __nx_rex_running $history_dir/$rex_id.running
    set -g __nx_rex_seq 0
    set -q __nx_rex_follow_delay; or set -g __nx_rex_follow_delay 45

    function __nx_rex_follow --on-event fish_preexec
        string match -qr '^\s*claude(\s|$)' -- $argv[1]; and return
        set __nx_rex_seq (math $__nx_rex_seq + 1)
        set -l command $fish_pid:$__nx_rex_seq
        echo $command >$__nx_rex_running
        sh -c 'sleep "$1"; read -r command <"$2" && [ "$command" = "$3" ] && exec nx-agents save-block "$4" --follow "$5"' sh \
            $__nx_rex_follow_delay $__nx_rex_running $command $REX_BLOCK $fish_pid >/dev/null 2>&1 &
        disown $last_pid 2>/dev/null
    end

    function __nx_rex_save --on-event fish_postexec
        set -l code $status
        true >$__nx_rex_running
        test $code -eq 129; and return
        LC_ALL=C jobs | string match -qr '\tstopped\t'; or true >$__nx_rex_returned
        nx-agents save-block $REX_BLOCK >/dev/null 2>&1 &
        disown $last_pid 2>/dev/null
    end
end
