# Completions for nx command

function __nx_subcommands
    path basename -- $HOME/.nx/bin/nx-* $HOME/.nx/fallback/bin/nx-* | string replace -r '^nx-' '' | path sort -u
    command -q nx-memory; and echo memory
end

# Get completions for a specific nx-* command (just-based)
function __nx_subcommand_recipes
    set -l cmd $argv[1]
    set -l bin (command -s nx-$cmd); or return
    head -c 64 -- $bin 2>/dev/null | grep -qa '^#!.*just'; or return
    nx-$cmd --summary </dev/null 2>/dev/null | string split ' '
end

# Check if we already have a subcommand
function __nx_needs_subcommand
    set -l tokens (commandline -opc)
    test (count $tokens) -eq 1
end

# Get the current subcommand
function __nx_current_subcommand
    set -l tokens (commandline -opc)
    if test (count $tokens) -ge 2
        echo $tokens[2]
    end
end

# Complete subcommands (clean, repl, sync, refresh, orbstack, etc.)
complete -c nx -f -n __nx_needs_subcommand -a '(__nx_subcommands)'

# Complete recipes for each subcommand
complete -c nx -f -n 'not __nx_needs_subcommand' -a '(__nx_subcommand_recipes (__nx_current_subcommand))'
