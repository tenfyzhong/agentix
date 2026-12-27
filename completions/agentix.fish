# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_agentix_global_optspecs
    string join \n c/config= h/help V/version
end

function __fish_agentix_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_agentix_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_agentix_using_subcommand
    set -l cmd (__fish_agentix_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c agentix -n "__fish_agentix_needs_command" -s c -l config -r -F
complete -c agentix -n "__fish_agentix_needs_command" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_needs_command" -s V -l version -d 'Print version'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "codex" -d 'Manage the optional shell integration for Codex'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "launch-codex"
complete -c agentix -n "__fish_agentix_needs_command" -f -a "launch-codex-proxy"
complete -c agentix -n "__fish_agentix_needs_command" -f -a "env" -d 'Print configured environment exports for the calling shell'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "launch-antigravity"
complete -c agentix -n "__fish_agentix_needs_command" -f -a "launch-open-code"
complete -c agentix -n "__fish_agentix_needs_command" -f -a "serve" -d 'Run the Agentix bridge until interrupted'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "reload" -d 'Reload the running server configuration without restarting the process'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "doctor" -d 'Validate configuration, credentials, and the selected agent transport'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "client" -d 'Use the running Agentix server for local diagnostics and setup'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "completions" -d 'Print a shell completion script to stdout'
complete -c agentix -n "__fish_agentix_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and not __fish_seen_subcommand_from install uninstall help" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and not __fish_seen_subcommand_from install uninstall help" -f -a "install" -d 'Install the Codex PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and not __fish_seen_subcommand_from install uninstall help" -f -a "uninstall" -d 'Remove the PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and not __fish_seen_subcommand_from install uninstall help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from install" -l shell -r -f -a "bash\t''
zsh\t''
fish\t''"
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from install" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from uninstall" -l shell -r -f -a "bash\t''
zsh\t''
fish\t''"
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from uninstall" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from help" -f -a "install" -d 'Install the Codex PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from help" -f -a "uninstall" -d 'Remove the PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand codex; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand launch-codex" -l command -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-codex" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand launch-codex-proxy" -l listen -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-codex-proxy" -l command -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-codex-proxy" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand env" -l shell -d 'Override automatic shell detection' -r -f -a "sh\t''
bash\t''
zsh\t''
fish\t''
powershell\t''
pwsh\t''"
complete -c agentix -n "__fish_agentix_using_subcommand env" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand launch-antigravity" -l command -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-antigravity" -l state-dir -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-antigravity" -l endpoint -r
complete -c agentix -n "__fish_agentix_using_subcommand launch-antigravity" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand launch-open-code" -l command -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-open-code" -l state-dir -r -F
complete -c agentix -n "__fish_agentix_using_subcommand launch-open-code" -l endpoint -r
complete -c agentix -n "__fish_agentix_using_subcommand launch-open-code" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-auth -d 'Authentication for the Codex proxy WebSocket listener' -r -f -a "capability-token\t''
signed-bearer-token\t''"
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-token-file -d 'Absolute path to the capability-token file' -r -F
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-token-pass -d 'Pass entry containing the credential; requires working pinentry' -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-token-sha256 -d 'SHA-256 verifier for the capability token (64 hex digits)' -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-shared-secret-file -d 'Absolute path to the HS256 JWT shared-secret file (at least 32 bytes)' -r -F
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-shared-secret-pass -d 'Pass entry containing the credential; requires working pinentry' -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-issuer -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-audience -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -l ws-max-clock-skew-seconds -d 'JWT validation clock tolerance; defaults to 30 seconds' -r
complete -c agentix -n "__fish_agentix_using_subcommand serve" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand reload" -l endpoint -d 'Connect directly, even if the local configuration is invalid' -r
complete -c agentix -n "__fish_agentix_using_subcommand reload" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand doctor" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "claim" -d 'Generate a temporary in-memory owner claim code for the selected IM channel'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "sessions" -d 'List sessions available through the running Agentix server'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "send" -d 'Send a prompt to an original session, or steer its active turn'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "stop" -d 'Stop a turn in an original session'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "history" -d 'Read a session\'s conversation history'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "command" -d 'Run a typed session command supplied as JSON'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "call" -d 'Ask the server to send a raw JSON RPC request to Codex'
complete -c agentix -n "__fish_agentix_using_subcommand client; and not __fish_seen_subcommand_from claim sessions send stop history command call help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from claim" -l ttl-minutes -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from claim" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from sessions" -l cursor -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from sessions" -l limit -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from sessions" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from send" -l turn -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from send" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from stop" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from history" -l cursor -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from history" -l limit -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from history" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from command" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from call" -l params -r
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from call" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "claim" -d 'Generate a temporary in-memory owner claim code for the selected IM channel'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "sessions" -d 'List sessions available through the running Agentix server'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "send" -d 'Send a prompt to an original session, or steer its active turn'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "stop" -d 'Stop a turn in an original session'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "history" -d 'Read a session\'s conversation history'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "command" -d 'Run a typed session command supplied as JSON'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "call" -d 'Ask the server to send a raw JSON RPC request to Codex'
complete -c agentix -n "__fish_agentix_using_subcommand client; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand completions" -s h -l help -d 'Print help'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "codex" -d 'Manage the optional shell integration for Codex'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "launch-codex"
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "launch-codex-proxy"
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "env" -d 'Print configured environment exports for the calling shell'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "launch-antigravity"
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "launch-open-code"
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "serve" -d 'Run the Agentix bridge until interrupted'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "reload" -d 'Reload the running server configuration without restarting the process'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "doctor" -d 'Validate configuration, credentials, and the selected agent transport'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "client" -d 'Use the running Agentix server for local diagnostics and setup'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "completions" -d 'Print a shell completion script to stdout'
complete -c agentix -n "__fish_agentix_using_subcommand help; and not __fish_seen_subcommand_from codex launch-codex launch-codex-proxy env launch-antigravity launch-open-code serve reload doctor client completions help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from codex" -f -a "install" -d 'Install the Codex PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from codex" -f -a "uninstall" -d 'Remove the PATH entry for the current shell'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "claim" -d 'Generate a temporary in-memory owner claim code for the selected IM channel'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "sessions" -d 'List sessions available through the running Agentix server'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "send" -d 'Send a prompt to an original session, or steer its active turn'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "stop" -d 'Stop a turn in an original session'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "history" -d 'Read a session\'s conversation history'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "command" -d 'Run a typed session command supplied as JSON'
complete -c agentix -n "__fish_agentix_using_subcommand help; and __fish_seen_subcommand_from client" -f -a "call" -d 'Ask the server to send a raw JSON RPC request to Codex'
