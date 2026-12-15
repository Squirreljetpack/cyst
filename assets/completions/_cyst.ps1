
using namespace System.Management.Automation
using namespace System.Management.Automation.Language

Register-ArgumentCompleter -Native -CommandName 'cyst' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)

    $commandElements = $commandAst.CommandElements
    $command = @(
        'cyst'
        for ($i = 1; $i -lt $commandElements.Count; $i++) {
            $element = $commandElements[$i]
            if ($element -isnot [StringConstantExpressionAst] -or
                $element.StringConstantType -ne [StringConstantType]::BareWord -or
                $element.Value.StartsWith('-') -or
                $element.Value -eq $wordToComplete) {
                break
        }
        $element.Value
    }) -join ';'

    $completions = @(switch ($command) {
        'cyst' {
            [CompletionResult]::new('-H', '-H ', [CompletionResultType]::ParameterName, 'Manage a remote host over SSH')
            [CompletionResult]::new('--host', '--host', [CompletionResultType]::ParameterName, 'Manage a remote host over SSH')
            [CompletionResult]::new('-t', '-t', [CompletionResultType]::ParameterName, 'Limit to these unit types')
            [CompletionResult]::new('--type', '--type', [CompletionResultType]::ParameterName, 'Limit to these unit types')
            [CompletionResult]::new('--state', '--state', [CompletionResultType]::ParameterName, 'Initial state filter')
            [CompletionResult]::new('-F', '-F ', [CompletionResultType]::ParameterName, 'Fullscreen mode')
            [CompletionResult]::new('--fullscreen', '--fullscreen', [CompletionResultType]::ParameterName, 'Fullscreen mode')
            [CompletionResult]::new('-u', '-u', [CompletionResultType]::ParameterName, 'User scope only')
            [CompletionResult]::new('--user', '--user', [CompletionResultType]::ParameterName, 'User scope only')
            [CompletionResult]::new('-s', '-s', [CompletionResultType]::ParameterName, 'System scope only (default: both)')
            [CompletionResult]::new('--system', '--system', [CompletionResultType]::ParameterName, 'System scope only (default: both)')
            [CompletionResult]::new('-R', '-R ', [CompletionResultType]::ParameterName, 'Fuzzy-pick a remote host from ~/.ssh/config before running')
            [CompletionResult]::new('--remote', '--remote', [CompletionResultType]::ParameterName, 'Fuzzy-pick a remote host from ~/.ssh/config before running')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Machine-readable JSON output for query subcommands')
            [CompletionResult]::new('-q', '-q', [CompletionResultType]::ParameterName, 'Reduce the verbosity level')
            [CompletionResult]::new('-v', '-v', [CompletionResultType]::ParameterName, 'Increase the verbosity level')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('-V', '-V ', [CompletionResultType]::ParameterName, 'Print version')
            [CompletionResult]::new('--version', '--version', [CompletionResultType]::ParameterName, 'Print version')
            [CompletionResult]::new('logs', 'logs', [CompletionResultType]::ParameterValue, 'Show journalctl output or follow logs')
            [CompletionResult]::new('print', 'print', [CompletionResultType]::ParameterValue, 'Pick unit(s) and print their names')
            [CompletionResult]::new('config', 'config', [CompletionResultType]::ParameterValue, 'Config and keybind inspection')
            break
        }
        'cyst;logs' {
            [CompletionResult]::new('-n', '-n', [CompletionResultType]::ParameterName, 'n')
            [CompletionResult]::new('--lines', '--lines', [CompletionResultType]::ParameterName, 'lines')
            [CompletionResult]::new('-b', '-b', [CompletionResultType]::ParameterName, 'b')
            [CompletionResult]::new('--boot', '--boot', [CompletionResultType]::ParameterName, 'boot')
            [CompletionResult]::new('-p', '-p', [CompletionResultType]::ParameterName, 'p')
            [CompletionResult]::new('--priority', '--priority', [CompletionResultType]::ParameterName, 'priority')
            [CompletionResult]::new('-g', '-g', [CompletionResultType]::ParameterName, 'g')
            [CompletionResult]::new('--grep', '--grep', [CompletionResultType]::ParameterName, 'grep')
            [CompletionResult]::new('--since', '--since', [CompletionResultType]::ParameterName, 'since')
            [CompletionResult]::new('--until', '--until', [CompletionResultType]::ParameterName, 'until')
            [CompletionResult]::new('-f', '-f', [CompletionResultType]::ParameterName, 'f')
            [CompletionResult]::new('--follow', '--follow', [CompletionResultType]::ParameterName, 'follow')
            [CompletionResult]::new('-a', '-a', [CompletionResultType]::ParameterName, 'All journal messages (not just one unit)')
            [CompletionResult]::new('--all', '--all', [CompletionResultType]::ParameterName, 'All journal messages (not just one unit)')
            [CompletionResult]::new('-k', '-k', [CompletionResultType]::ParameterName, 'Kernel messages only')
            [CompletionResult]::new('--kernel', '--kernel', [CompletionResultType]::ParameterName, 'Kernel messages only')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;print' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;config' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('path', 'path', [CompletionResultType]::ParameterValue, 'Print the active configuration paths')
            [CompletionResult]::new('check', 'check', [CompletionResultType]::ParameterValue, 'Validate config.toml and mm.toml')
            [CompletionResult]::new('aliases', 'aliases', [CompletionResultType]::ParameterValue, 'List configured aliases')
            [CompletionResult]::new('showbinds', 'showbinds', [CompletionResultType]::ParameterValue, 'Render the live merged keybindings')
            [CompletionResult]::new('dump', 'dump', [CompletionResultType]::ParameterValue, 'Write default templates (TTY) or print resolved config (piped)')
            break
        }
        'cyst;config;path' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;config;check' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;config;aliases' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;config;showbinds' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
        'cyst;config;dump' {
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            break
        }
    })

    $completions.Where{ $_.CompletionText -like "$wordToComplete*" } |
        Sort-Object -Property ListItemText
}
