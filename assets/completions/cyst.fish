# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_cyst_global_optspecs
    string join \n u/user s/system H/host= R/remote t/type= state= F/fullscreen= json q v h/help V/version
end

function __fish_cyst_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_cyst_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_cyst_using_subcommand
    set -l cmd (__fish_cyst_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c cyst -n "__fish_cyst_needs_command" -s H -l host -d 'Manage a remote host over SSH' -r
complete -c cyst -n "__fish_cyst_needs_command" -s t -l type -d 'Limit to these unit types' -r -f -a "service\t''
timer\t''
socket\t''
path\t''
mount\t''
automount\t''
target\t''
slice\t''
scope\t''
device\t''
swap\t''"
complete -c cyst -n "__fish_cyst_needs_command" -l state -d 'Initial state filter' -r -f -a "active\t''
inactive\t''
failed\t''
enabled\t''
disabled\t''
static\t''
masked\t''
loaded\t''
not-found\t''"
complete -c cyst -n "__fish_cyst_needs_command" -s F -l fullscreen -d 'Fullscreen mode' -r -f -a "true\t''
false\t''
reverse\t''
auto\t''"
complete -c cyst -n "__fish_cyst_needs_command" -s u -l user -d 'User scope only'
complete -c cyst -n "__fish_cyst_needs_command" -s s -l system -d 'System scope only (default: both)'
complete -c cyst -n "__fish_cyst_needs_command" -s R -l remote -d 'Fuzzy-pick a remote host from ~/.ssh/config before running'
complete -c cyst -n "__fish_cyst_needs_command" -l json -d 'Machine-readable JSON output for query subcommands'
complete -c cyst -n "__fish_cyst_needs_command" -s q -d 'Reduce the verbosity level'
complete -c cyst -n "__fish_cyst_needs_command" -s v -d 'Increase the verbosity level'
complete -c cyst -n "__fish_cyst_needs_command" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_needs_command" -s V -l version -d 'Print version'
complete -c cyst -n "__fish_cyst_needs_command" -f -a "logs" -d 'Show journalctl output or follow logs'
complete -c cyst -n "__fish_cyst_needs_command" -f -a "print" -d 'Pick unit(s) and print their names'
complete -c cyst -n "__fish_cyst_needs_command" -f -a "config" -d 'Config and keybind inspection'
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s n -l lines -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s b -l boot -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s p -l priority -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s g -l grep -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -l since -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -l until -r
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s f -l follow
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s a -l all -d 'All journal messages (not just one unit)'
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s k -l kernel -d 'Kernel messages only'
complete -c cyst -n "__fish_cyst_using_subcommand logs" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand print" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -f -a "path" -d 'Print the active configuration paths'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -f -a "check" -d 'Validate config.toml and mm.toml'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -f -a "aliases" -d 'List configured aliases'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -f -a "showbinds" -d 'Render the live merged keybindings'
complete -c cyst -n "__fish_cyst_using_subcommand config; and not __fish_seen_subcommand_from path check aliases showbinds dump" -f -a "dump" -d 'Write default templates (TTY) or print resolved config (piped)'
complete -c cyst -n "__fish_cyst_using_subcommand config; and __fish_seen_subcommand_from path" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and __fish_seen_subcommand_from check" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and __fish_seen_subcommand_from aliases" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and __fish_seen_subcommand_from showbinds" -s h -l help -d 'Print help'
complete -c cyst -n "__fish_cyst_using_subcommand config; and __fish_seen_subcommand_from dump" -s h -l help -d 'Print help'
