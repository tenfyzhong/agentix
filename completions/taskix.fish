# Print an optspec for argparse to handle cmd's options that are independent of any subcommand.
function __fish_taskix_global_optspecs
    string join \n config= json offline project= actor= executor= session= delegated-by= lease-token= expect-revision= idempotency-key= h/help V/version
end

function __fish_taskix_needs_command
    # Figure out if the current invocation already has a command.
    set -l cmd (commandline -opc)
    set -e cmd[1]
    argparse -s (__fish_taskix_global_optspecs) -- $cmd 2>/dev/null
    or return
    if set -q argv[1]
        # Also print the command, so this can be used to figure out what it is.
        echo $argv[1]
        return 1
    end
    return 0
end

function __fish_taskix_using_subcommand
    set -l cmd (__fish_taskix_needs_command)
    test -z "$cmd"
    and return 1
    contains -- $cmd[1] $argv
end

complete -c taskix -n "__fish_taskix_needs_command" -l config -r -F
complete -c taskix -n "__fish_taskix_needs_command" -l project -r
complete -c taskix -n "__fish_taskix_needs_command" -l actor -r
complete -c taskix -n "__fish_taskix_needs_command" -l executor -r
complete -c taskix -n "__fish_taskix_needs_command" -l session -r
complete -c taskix -n "__fish_taskix_needs_command" -l delegated-by -r
complete -c taskix -n "__fish_taskix_needs_command" -l lease-token -r
complete -c taskix -n "__fish_taskix_needs_command" -l expect-revision -r
complete -c taskix -n "__fish_taskix_needs_command" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_needs_command" -l json
complete -c taskix -n "__fish_taskix_needs_command" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_needs_command" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_needs_command" -s V -l version -d 'Print version'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "env" -d 'Print configured environment exports for the calling shell'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "issue" -d 'Manage Project deliverables across multiple execution Jobs'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "milestone" -d 'Organize Issues into basic Project Milestones'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "serve" -d 'Run Taskix services until interrupted'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "reload" -d 'Reload configuration for future service work'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "memory" -d 'Maintain and retrieve project memory through a local service'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "conversation" -d 'Inspect and attach session discussion turns'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "completions" -d 'Print a shell completion script without loading task configuration'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "init" -d 'Create configuration, initialize `SQLite` storage, and generate task documents'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "obsidian" -d 'Install and configure Obsidian task views in the configured vault'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "doctor" -d 'Check service configuration, availability, Plan files and document synchronization'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "status" -d 'Inspect task management, Memory, Decisions and metrics availability'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "sync" -d 'Regenerate task documents from the current database state'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "project" -d 'Register, inspect, archive, or delete Projects shared across worktrees'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "job" -d 'Manage Jobs that group Tasks for an independently deliverable requirement'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "task" -d 'Manage Task dependencies, ownership leases, and execution status'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "plan" -d 'Publish, revise, or inspect the execution Plan in a Task note'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "context" -d 'Show Task, Job, lease, Plan, and document context for a session or explicit IDs'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "routing" -d 'Read bounded routing facts for host-side classifiers'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "hook" -d 'Handle agent session lifecycle events and maintain Task leases'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "event" -d 'Inspect the ordered audit log of task coordination events'
complete -c taskix -n "__fish_taskix_needs_command" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand env" -l shell -d 'Override automatic shell detection' -r -f -a "sh\t''
bash\t''
zsh\t''
fish\t''
powershell\t''
pwsh\t''"
complete -c taskix -n "__fish_taskix_using_subcommand env" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand env" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand env" -l json
complete -c taskix -n "__fish_taskix_using_subcommand env" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand env" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "create" -d 'Create a project deliverable using the shared Issue document template'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "update" -d 'Edit requirement, acceptance criteria, notes, or Milestone association'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "list" -d 'List Issues with predicates applied before pagination'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "show" -d 'Show a requirement, acceptance criteria, Milestone, and associated Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "start" -d 'Mark a TODO Issue active without creating execution work'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "submit" -d 'Submit a deliverable after every associated Job is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "approve" -d 'Record human acceptance of an Issue awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "reject" -d 'Return an Issue to ACTIVE with a human rejection reason'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "cancel" -d 'Cancel an Issue and revoke all related execution leases'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "reopen" -d 'Reopen a terminal Issue while preserving all historical Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "archive" -d 'Archive a completed or cancelled Issue document'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "unarchive" -d 'Restore an archived Issue without changing its lifecycle'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and not __fish_seen_subcommand_from create update list show start submit approve reject cancel reopen archive unarchive help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l type -d 'Classification label for this Issue' -r -f -a "feature\t''
bug\t''
enhancement\t''
documentation\t''
question\t''
refactor\t''"
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l requirement -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l acceptance -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l notes -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l milestone -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l clear-type
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l unlink-milestone
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from create" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l type -d 'Classification label for this Issue' -r -f -a "feature\t''
bug\t''
enhancement\t''
documentation\t''
question\t''
refactor\t''"
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l requirement -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l acceptance -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l notes -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l milestone -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l clear-type
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l unlink-milestone
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from update" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l status -r -f -a "TODO\t''
ACTIVE\t''
PENDING_REVIEW\t''
COMPLETED\t''
CANCELLED\t''
ALL\t''"
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l milestone -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l archived
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from start" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from submit" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from approve" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reject" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from cancel" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from reopen" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from archive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from unarchive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "create" -d 'Create a project deliverable using the shared Issue document template'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "update" -d 'Edit requirement, acceptance criteria, notes, or Milestone association'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "list" -d 'List Issues with predicates applied before pagination'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show a requirement, acceptance criteria, Milestone, and associated Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "start" -d 'Mark a TODO Issue active without creating execution work'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "submit" -d 'Submit a deliverable after every associated Job is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "approve" -d 'Record human acceptance of an Issue awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "reject" -d 'Return an Issue to ACTIVE with a human rejection reason'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "cancel" -d 'Cancel an Issue and revoke all related execution leases'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "reopen" -d 'Reopen a terminal Issue while preserving all historical Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "archive" -d 'Archive a completed or cancelled Issue document'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "unarchive" -d 'Restore an archived Issue without changing its lifecycle'
complete -c taskix -n "__fish_taskix_using_subcommand issue; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "create" -d 'Create a basic Project Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "update" -d 'Edit a Milestone\'s title, goal, order, or optional due date'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "list" -d 'List Milestones in Project order'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "show" -d 'Show a Milestone and Issue acceptance counts'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "start" -d 'Start a planned Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "complete" -d 'Complete a Milestone after every associated Issue is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "cancel" -d 'Cancel a Milestone without cancelling its Issues or Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "reopen" -d 'Reopen a terminal Milestone as planned'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "archive" -d 'Archive a terminal Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "unarchive" -d 'Restore an archived Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "delete" -d 'Delete a Milestone after unlinking or reassigning its Issues'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and not __fish_seen_subcommand_from create update list show start complete cancel reopen archive unarchive delete help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l goal -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l order -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l due-date -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l clear-due-date
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from create" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l goal -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l order -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l due-date -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l clear-due-date
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from update" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from start" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from complete" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from cancel" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from reopen" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from archive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from unarchive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l json
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from delete" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "create" -d 'Create a basic Project Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "update" -d 'Edit a Milestone\'s title, goal, order, or optional due date'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "list" -d 'List Milestones in Project order'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show a Milestone and Issue acceptance counts'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "start" -d 'Start a planned Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "complete" -d 'Complete a Milestone after every associated Issue is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "cancel" -d 'Cancel a Milestone without cancelling its Issues or Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "reopen" -d 'Reopen a terminal Milestone as planned'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "archive" -d 'Archive a terminal Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "unarchive" -d 'Restore an archived Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "delete" -d 'Delete a Milestone after unlinking or reassigning its Issues'
complete -c taskix -n "__fish_taskix_using_subcommand milestone; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l json
complete -c taskix -n "__fish_taskix_using_subcommand serve" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand serve" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l json
complete -c taskix -n "__fish_taskix_using_subcommand reload" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand reload" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "sync" -d 'Restore one page of read-only project memory notes from the database'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "document" -d 'Read the authoritative Markdown for a managed vault-relative memory path'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "projection-status" -d 'Inspect pending publication and preserved edit conflicts'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "search" -d 'Search project memory (offline FTS fallback is available)'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "show" -d 'Read one current or historical memory'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "list" -d 'List a bounded memory page'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "context" -d 'Retrieve a small context, deduplicated within a session'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "source" -d 'Inspect original evidence; use --message to read a bounded text page'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "create" -d 'Add a memory from a JSON `MemoryInput` document through the service'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "update" -d 'Update a memory with an explicit expected revision'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "forget" -d 'Remove a memory from retrieval and suppress replay of its evidence'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "set-status" -d 'Change lifecycle status while preserving history'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "reindex" -d 'Rebuild a bounded FTS page without changing memory content'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "compact" -d 'Enqueue a bounded page of low-priority semantic compaction proposals'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "work" -d 'Inspect one durable maintenance task and its audit'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "retry" -d 'Retry failed work against its current source revision'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "receipt" -d 'Inspect receipt coverage; optionally wait with a deadline'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "backfill" -d 'Explicitly backfill a bounded page of a historical Job'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "ask" -d 'Run a separately limited, read-only Agent query with citations'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and not __fish_seen_subcommand_from sync document projection-status search show list context source create update forget set-status reindex compact work retry receipt backfill ask help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from sync" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from document" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from projection-status" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from search" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l all
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l turn -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l budget -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from context" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l message -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l offset -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from source" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l file -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from create" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l file -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from update" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from forget" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from set-status" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from reindex" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from compact" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from work" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from retry" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l wait-seconds -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from receipt" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l offset -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from backfill" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l json
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from ask" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "sync" -d 'Restore one page of read-only project memory notes from the database'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "document" -d 'Read the authoritative Markdown for a managed vault-relative memory path'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "projection-status" -d 'Inspect pending publication and preserved edit conflicts'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "search" -d 'Search project memory (offline FTS fallback is available)'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "show" -d 'Read one current or historical memory'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "list" -d 'List a bounded memory page'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "context" -d 'Retrieve a small context, deduplicated within a session'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "source" -d 'Inspect original evidence; use --message to read a bounded text page'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "create" -d 'Add a memory from a JSON `MemoryInput` document through the service'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "update" -d 'Update a memory with an explicit expected revision'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "forget" -d 'Remove a memory from retrieval and suppress replay of its evidence'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "set-status" -d 'Change lifecycle status while preserving history'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "reindex" -d 'Rebuild a bounded FTS page without changing memory content'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "compact" -d 'Enqueue a bounded page of low-priority semantic compaction proposals'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "work" -d 'Inspect one durable maintenance task and its audit'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "retry" -d 'Retry failed work against its current source revision'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "receipt" -d 'Inspect receipt coverage; optionally wait with a deadline'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "backfill" -d 'Explicitly backfill a bounded page of a historical Job'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "ask" -d 'Run a separately limited, read-only Agent query with citations'
complete -c taskix -n "__fish_taskix_using_subcommand memory; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -f -a "list" -d 'Read pending turns in source order, including their selection revision'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -f -a "show" -d 'Read a turn\'s original messages and current binding'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -f -a "attach" -d 'Attach selected discussion turns to an ACTIVE session Job'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and not __fish_seen_subcommand_from list show attach help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l full -d 'Include original message bodies instead of only the bounded index'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l turn -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l conversation-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l json
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from attach" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from help" -f -a "list" -d 'Read pending turns in source order, including their selection revision'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from help" -f -a "show" -d 'Read a turn\'s original messages and current binding'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from help" -f -a "attach" -d 'Attach selected discussion turns to an ACTIVE session Job'
complete -c taskix -n "__fish_taskix_using_subcommand conversation; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l json
complete -c taskix -n "__fish_taskix_using_subcommand completions" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand completions" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand init" -l root -r -f -a "(__fish_complete_directories)"
complete -c taskix -n "__fish_taskix_using_subcommand init" -l directory -r -f -a "(__fish_complete_directories)"
complete -c taskix -n "__fish_taskix_using_subcommand init" -l database -r -F
complete -c taskix -n "__fish_taskix_using_subcommand init" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand init" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand init" -l json
complete -c taskix -n "__fish_taskix_using_subcommand init" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand init" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "connection" -d 'Read the Obsidian connection configuration without loading task records'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "show" -d 'Query one registered Task, Job, Issue, or Milestone by its exact ID'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "sync" -d 'Import editable content from one registered Issue or Milestone note'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "snapshot" -d 'Query registered notes and authoritative status properties without lease credentials'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "setup" -d 'Install native Bases task boards (Obsidian 1.14+) and Taskix Sync, then reload the vault'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and not __fish_seen_subcommand_from connection show sync snapshot setup help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from connection" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from sync" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from snapshot" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l no-reload -d 'Skip Obsidian CLI calls; close Obsidian before setup and reopen it afterward'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l json
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from setup" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "connection" -d 'Read the Obsidian connection configuration without loading task records'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "show" -d 'Query one registered Task, Job, Issue, or Milestone by its exact ID'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "sync" -d 'Import editable content from one registered Issue or Milestone note'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "snapshot" -d 'Query registered notes and authoritative status properties without lease credentials'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "setup" -d 'Install native Bases task boards (Obsidian 1.14+) and Taskix Sync, then reload the vault'
complete -c taskix -n "__fish_taskix_using_subcommand obsidian; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l json
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand doctor" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand status" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand status" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand status" -l json
complete -c taskix -n "__fish_taskix_using_subcommand status" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand status" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l pending -d 'Retry only pending document publications without a full rebuild'
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l json
complete -c taskix -n "__fish_taskix_using_subcommand sync" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand sync" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "check" -d 'Check automatic tracking policy without opening storage'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "delete" -d 'Delete the Project, its work, and its entire generated document directory'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "register" -d 'Register a Project using its root directory and Git identity when available'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "mv" -d 'Rebind an existing Project after moving its workspace; preserve its ID and work'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "merge" -d 'Combine duplicate Projects with the same Git origin and preserve their work'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "list" -d 'List unarchived Projects, or archived Projects with --archived'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "show" -d 'Show a Project\'s identity, root directory, and archival state'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "archive" -d 'Archive a Project after all of its Jobs are closed'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "unarchive" -d 'Restore an archived Project to the active project views'
complete -c taskix -n "__fish_taskix_using_subcommand project; and not __fish_seen_subcommand_from check delete register mv merge list show archive unarchive help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l path -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from check" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from delete" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l root -r -f -a "(__fish_complete_directories)"
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from register" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l root -d 'New workspace directory (defaults to the current directory)' -r -f -a "(__fish_complete_directories)"
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l remote -d 'Override the destination\'s Git origin URL' -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from mv" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l second-revision -d 'Expected revision of the second Project (--expect-revision guards the first)' -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from merge" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l archived
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from archive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from unarchive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "check" -d 'Check automatic tracking policy without opening storage'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "delete" -d 'Delete the Project, its work, and its entire generated document directory'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "register" -d 'Register a Project using its root directory and Git identity when available'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "mv" -d 'Rebind an existing Project after moving its workspace; preserve its ID and work'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "merge" -d 'Combine duplicate Projects with the same Git origin and preserve their work'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "list" -d 'List unarchived Projects, or archived Projects with --archived'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show a Project\'s identity, root directory, and archival state'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "archive" -d 'Archive a Project after all of its Jobs are closed'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "unarchive" -d 'Restore an archived Project to the active project views'
complete -c taskix -n "__fish_taskix_using_subcommand project; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "followup" -d 'Resume a pending Job with a supplemental user prompt'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "submit" -d 'Submit an ACTIVE Job for review once all non-cancelled Tasks are DONE'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "approve" -d 'Record human acceptance of a Job awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "reject" -d 'Return a Job awaiting review to ACTIVE, preserving its Tasks'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "delete" -d 'Delete the Job, its Tasks, and their Plan documents'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "create" -d 'Create a Job with a title and acceptance goal in the selected Project'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "update" -d 'Change a Job\'s display name, title, acceptance goal, or original prompt'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "list" -d 'List Jobs, optionally filtered by Project, status, or date'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "show" -d 'Show a Job\'s goal, status, and lifecycle metadata'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "cancel" -d 'Cancel a Job and its unfinished Tasks after their leases have been released'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "archive" -d 'Archive a closed Job and move its document to the archive'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "unarchive" -d 'Restore an archived Job document without changing its completion status'
complete -c taskix -n "__fish_taskix_using_subcommand job; and not __fish_seen_subcommand_from followup submit approve reject delete create update list show cancel archive unarchive help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l issue -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l issue-revision -d 'Revision read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l issue-content-hash -d 'Requirement hash read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l prompt -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l conversation-turn -d 'Related session turns selected by the decision service or the agent; repeat to include several' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l conversation-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l conversation-target -d 'Fingerprint of the target used by the discussion classifier' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from followup" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l review-policy -d 'Apply a provider completion decision atomically with this transition' -r -f -a "required\t''
none\t''"
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l expect-job-revision -d 'Reject a decision based on an outdated Job snapshot' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from submit" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from approve" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from reject" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from delete" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l issue -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l issue-revision -d 'Revision read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l issue-content-hash -d 'Requirement hash read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l goal -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l prompt -d 'Original user prompt, preserved verbatim in the Job document' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l conversation-turn -d 'Related session turns selected by the decision service or the agent; repeat to include several' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l conversation-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l conversation-target -d 'Fingerprint of the target used by the discussion classifier' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l review-policy -r -f -a "required\t''
none\t''"
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from create" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l issue -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l issue-revision -d 'Revision read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l issue-content-hash -d 'Requirement hash read from the selected Issue before association' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l goal -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l prompt -d 'Replace the original user prompt; an empty string clears it' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l review-policy -r -f -a "required\t''
none\t''"
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l unlink-issue
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from update" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l issue -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l period -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l created-from -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l created-to -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l limit -d 'Maximum number of matching Jobs to return' -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l unassociated
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l active
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l pending-review
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l completed
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l archived
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from cancel" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from archive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l json
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from unarchive" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "followup" -d 'Resume a pending Job with a supplemental user prompt'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "submit" -d 'Submit an ACTIVE Job for review once all non-cancelled Tasks are DONE'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "approve" -d 'Record human acceptance of a Job awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "reject" -d 'Return a Job awaiting review to ACTIVE, preserving its Tasks'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "delete" -d 'Delete the Job, its Tasks, and their Plan documents'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "create" -d 'Create a Job with a title and acceptance goal in the selected Project'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "update" -d 'Change a Job\'s display name, title, acceptance goal, or original prompt'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "list" -d 'List Jobs, optionally filtered by Project, status, or date'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show a Job\'s goal, status, and lifecycle metadata'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "cancel" -d 'Cancel a Job and its unfinished Tasks after their leases have been released'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "archive" -d 'Archive a closed Job and move its document to the archive'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "unarchive" -d 'Restore an archived Job document without changing its completion status'
complete -c taskix -n "__fish_taskix_using_subcommand job; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "add" -d 'Add a Task to a Job and create its note without publishing a Plan'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "update" -d 'Change a Task\'s display name, title, or board position'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "list" -d 'List Tasks, optionally filtered by Job, Project, status, or readiness'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "show" -d 'Show a Task\'s status, dependencies, Plan reference, and current lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "depend" -d 'Add a prerequisite Task in the same Project before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "undepend" -d 'Remove a prerequisite Task before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "claim" -d 'Acquire a planning lease using --executor and --session'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "start" -d 'Begin execution with the current lease, a published Plan, and DONE prerequisites'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "heartbeat" -d 'Renew a Task lease using its owning session and lease token'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "release" -d 'Release ownership and mark the Task BLOCKED with a handoff reason'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "block" -d 'Mark a Task BLOCKED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "wait" -d 'Mark a Task `WAITING_USER` with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "fail" -d 'Mark a Task FAILED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "done" -d 'Mark an EXECUTING Task DONE and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "cancel" -d 'Cancel a Task and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "retry" -d 'Return a FAILED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "reopen" -d 'Return a DONE or CANCELLED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand task; and not __fish_seen_subcommand_from add update list show depend undepend claim start heartbeat release block wait fail done cancel retry reopen help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l dependency -d 'ID of an existing prerequisite Task (repeat for multiple prerequisites)' -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from add" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l name -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l title -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l position -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from update" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l status -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l ready
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from depend" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from undepend" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from claim" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from start" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from heartbeat" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from release" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from block" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from wait" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l reason -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from fail" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l review-policy -d 'Apply a provider completion decision atomically with this transition' -r -f -a "required\t''
none\t''"
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l expect-job-revision -d 'Reject a decision based on an outdated Job snapshot' -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from done" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l review-policy -d 'Apply a provider completion decision atomically with this transition' -r -f -a "required\t''
none\t''"
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l expect-job-revision -d 'Reject a decision based on an outdated Job snapshot' -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from cancel" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from retry" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l json
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from reopen" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "add" -d 'Add a Task to a Job and create its note without publishing a Plan'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "update" -d 'Change a Task\'s display name, title, or board position'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "list" -d 'List Tasks, optionally filtered by Job, Project, status, or readiness'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show a Task\'s status, dependencies, Plan reference, and current lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "depend" -d 'Add a prerequisite Task in the same Project before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "undepend" -d 'Remove a prerequisite Task before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "claim" -d 'Acquire a planning lease using --executor and --session'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "start" -d 'Begin execution with the current lease, a published Plan, and DONE prerequisites'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "heartbeat" -d 'Renew a Task lease using its owning session and lease token'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "release" -d 'Release ownership and mark the Task BLOCKED with a handoff reason'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "block" -d 'Mark a Task BLOCKED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "wait" -d 'Mark a Task `WAITING_USER` with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "fail" -d 'Mark a Task FAILED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "done" -d 'Mark an EXECUTING Task DONE and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "cancel" -d 'Cancel a Task and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "retry" -d 'Return a FAILED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "reopen" -d 'Return a DONE or CANCELLED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand task; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -f -a "create" -d 'Publish a Plan from --body or --file while holding the Task lease'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -f -a "revise" -d 'Replace the Plan body in the same Task note while holding its lease'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -f -a "show" -d 'Show the current Plan\'s metadata and absolute file path for a Task'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and not __fish_seen_subcommand_from create revise show help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l body -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l file -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l json
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from create" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l body -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l file -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l json
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from revise" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l json
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from show" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from help" -f -a "create" -d 'Publish a Plan from --body or --file while holding the Task lease'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from help" -f -a "revise" -d 'Replace the Plan body in the same Task note while holding its lease'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from help" -f -a "show" -d 'Show the current Plan\'s metadata and absolute file path for a Task'
complete -c taskix -n "__fish_taskix_using_subcommand plan; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand context" -l task -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand context" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand context" -l json
complete -c taskix -n "__fish_taskix_using_subcommand context" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand context" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -f -a "metrics" -d 'Inspect optional decision statistics without loading the task database'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -f -a "snapshot" -d 'Refresh leases and Issue edits and return bounded prompt routing context'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -f -a "candidates" -d 'Read bounded ACTIVE and `PENDING_REVIEW` Jobs and their Tasks by exact Project ID'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -f -a "revision" -d 'Read only identity and lifecycle fields by exact Job ID'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and not __fish_seen_subcommand_from metrics snapshot candidates revision help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l json
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -f -a "report" -d 'Show adoption, fallback reasons, reviewed accuracy, and threshold comparisons'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -f -a "list" -d 'Show recent requests and their individual answer scores'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -f -a "label" -d 'Record human assessment of the full proposed route and Issue association'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from metrics" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l json
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from snapshot" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l json
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from candidates" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l json
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from revision" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from help" -f -a "metrics" -d 'Inspect optional decision statistics without loading the task database'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from help" -f -a "snapshot" -d 'Refresh leases and Issue edits and return bounded prompt routing context'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from help" -f -a "candidates" -d 'Read bounded ACTIVE and `PENDING_REVIEW` Jobs and their Tasks by exact Project ID'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from help" -f -a "revision" -d 'Read only identity and lifecycle fields by exact Job ID'
complete -c taskix -n "__fish_taskix_using_subcommand routing; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "record" -d 'Record visible user/assistant messages from a JSON array in the session Job'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "stop" -d 'Acknowledge turn completion without starting new work'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "session-start" -d 'Recover the session\'s Tasks blocked by interruption or lease expiry into planning'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "pre-compact" -d 'Submit staged Memory sources before compacting the current session'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "session-end" -d 'Submit staged Memory sources and release active Task leases'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "interrupt" -d 'Release an interrupted session\'s Task leases while preserving its Plans'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "heartbeat" -d 'Renew all active Task leases owned by the session'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and not __fish_seen_subcommand_from record stop session-start pre-compact session-end interrupt heartbeat help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l file -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from record" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from stop" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-start" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from pre-compact" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from session-end" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from interrupt" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l json
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from heartbeat" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "record" -d 'Record visible user/assistant messages from a JSON array in the session Job'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "stop" -d 'Acknowledge turn completion without starting new work'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "session-start" -d 'Recover the session\'s Tasks blocked by interruption or lease expiry into planning'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "pre-compact" -d 'Submit staged Memory sources before compacting the current session'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "session-end" -d 'Submit staged Memory sources and release active Task leases'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "interrupt" -d 'Release an interrupted session\'s Task leases while preserving its Plans'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "heartbeat" -d 'Renew all active Task leases owned by the session'
complete -c taskix -n "__fish_taskix_using_subcommand hook; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l json
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -f -a "policy" -d 'Inspect or configure automatic Taskix-owned event retention'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -f -a "maintain" -d 'Preview historical payload compaction and optional age-based pruning'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -f -a "list" -d 'List events after a sequence cursor, optionally filtered by Job and limited in count'
complete -c taskix -n "__fish_taskix_using_subcommand event; and not __fish_seen_subcommand_from policy maintain list help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l enabled -r -f -a "true\t''
false\t''"
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l retain-days -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l interval-seconds -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l json
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from policy" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l retain-days -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l prune -d 'Also delete events older than the retention period'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l apply -d 'Apply the previewed policy instead of reporting candidates only'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l vacuum -d 'Reclaim freed database pages after applying maintenance'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l json
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from maintain" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l job -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l after -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l limit -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l config -r -F
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l project -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l actor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l executor -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l session -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l delegated-by -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l lease-token -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l expect-revision -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l idempotency-key -r
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l json
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -l offline -d 'Access local storage directly for maintenance when the service is stopped'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from list" -s h -l help -d 'Print help'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from help" -f -a "policy" -d 'Inspect or configure automatic Taskix-owned event retention'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from help" -f -a "maintain" -d 'Preview historical payload compaction and optional age-based pruning'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from help" -f -a "list" -d 'List events after a sequence cursor, optionally filtered by Job and limited in count'
complete -c taskix -n "__fish_taskix_using_subcommand event; and __fish_seen_subcommand_from help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "env" -d 'Print configured environment exports for the calling shell'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "issue" -d 'Manage Project deliverables across multiple execution Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "milestone" -d 'Organize Issues into basic Project Milestones'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "serve" -d 'Run Taskix services until interrupted'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "reload" -d 'Reload configuration for future service work'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "memory" -d 'Maintain and retrieve project memory through a local service'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "conversation" -d 'Inspect and attach session discussion turns'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "completions" -d 'Print a shell completion script without loading task configuration'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "init" -d 'Create configuration, initialize `SQLite` storage, and generate task documents'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "obsidian" -d 'Install and configure Obsidian task views in the configured vault'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "doctor" -d 'Check service configuration, availability, Plan files and document synchronization'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "status" -d 'Inspect task management, Memory, Decisions and metrics availability'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "sync" -d 'Regenerate task documents from the current database state'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "project" -d 'Register, inspect, archive, or delete Projects shared across worktrees'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "job" -d 'Manage Jobs that group Tasks for an independently deliverable requirement'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "task" -d 'Manage Task dependencies, ownership leases, and execution status'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "plan" -d 'Publish, revise, or inspect the execution Plan in a Task note'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "context" -d 'Show Task, Job, lease, Plan, and document context for a session or explicit IDs'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "routing" -d 'Read bounded routing facts for host-side classifiers'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "hook" -d 'Handle agent session lifecycle events and maintain Task leases'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "event" -d 'Inspect the ordered audit log of task coordination events'
complete -c taskix -n "__fish_taskix_using_subcommand help; and not __fish_seen_subcommand_from env issue milestone serve reload memory conversation completions init obsidian doctor status sync project job task plan context routing hook event help" -f -a "help" -d 'Print this message or the help of the given subcommand(s)'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "create" -d 'Create a project deliverable using the shared Issue document template'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "update" -d 'Edit requirement, acceptance criteria, notes, or Milestone association'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "list" -d 'List Issues with predicates applied before pagination'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "show" -d 'Show a requirement, acceptance criteria, Milestone, and associated Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "start" -d 'Mark a TODO Issue active without creating execution work'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "submit" -d 'Submit a deliverable after every associated Job is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "approve" -d 'Record human acceptance of an Issue awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "reject" -d 'Return an Issue to ACTIVE with a human rejection reason'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "cancel" -d 'Cancel an Issue and revoke all related execution leases'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "reopen" -d 'Reopen a terminal Issue while preserving all historical Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "archive" -d 'Archive a completed or cancelled Issue document'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from issue" -f -a "unarchive" -d 'Restore an archived Issue without changing its lifecycle'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "create" -d 'Create a basic Project Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "update" -d 'Edit a Milestone\'s title, goal, order, or optional due date'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "list" -d 'List Milestones in Project order'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "show" -d 'Show a Milestone and Issue acceptance counts'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "start" -d 'Start a planned Milestone'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "complete" -d 'Complete a Milestone after every associated Issue is terminal'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "cancel" -d 'Cancel a Milestone without cancelling its Issues or Jobs'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "reopen" -d 'Reopen a terminal Milestone as planned'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "archive" -d 'Archive a terminal Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "unarchive" -d 'Restore an archived Milestone without changing its status'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from milestone" -f -a "delete" -d 'Delete a Milestone after unlinking or reassigning its Issues'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "sync" -d 'Restore one page of read-only project memory notes from the database'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "document" -d 'Read the authoritative Markdown for a managed vault-relative memory path'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "projection-status" -d 'Inspect pending publication and preserved edit conflicts'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "search" -d 'Search project memory (offline FTS fallback is available)'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "show" -d 'Read one current or historical memory'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "list" -d 'List a bounded memory page'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "context" -d 'Retrieve a small context, deduplicated within a session'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "source" -d 'Inspect original evidence; use --message to read a bounded text page'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "create" -d 'Add a memory from a JSON `MemoryInput` document through the service'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "update" -d 'Update a memory with an explicit expected revision'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "forget" -d 'Remove a memory from retrieval and suppress replay of its evidence'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "set-status" -d 'Change lifecycle status while preserving history'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "reindex" -d 'Rebuild a bounded FTS page without changing memory content'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "compact" -d 'Enqueue a bounded page of low-priority semantic compaction proposals'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "work" -d 'Inspect one durable maintenance task and its audit'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "retry" -d 'Retry failed work against its current source revision'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "receipt" -d 'Inspect receipt coverage; optionally wait with a deadline'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "backfill" -d 'Explicitly backfill a bounded page of a historical Job'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from memory" -f -a "ask" -d 'Run a separately limited, read-only Agent query with citations'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from conversation" -f -a "list" -d 'Read pending turns in source order, including their selection revision'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from conversation" -f -a "show" -d 'Read a turn\'s original messages and current binding'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from conversation" -f -a "attach" -d 'Attach selected discussion turns to an ACTIVE session Job'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from obsidian" -f -a "connection" -d 'Read the Obsidian connection configuration without loading task records'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from obsidian" -f -a "show" -d 'Query one registered Task, Job, Issue, or Milestone by its exact ID'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from obsidian" -f -a "sync" -d 'Import editable content from one registered Issue or Milestone note'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from obsidian" -f -a "snapshot" -d 'Query registered notes and authoritative status properties without lease credentials'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from obsidian" -f -a "setup" -d 'Install native Bases task boards (Obsidian 1.14+) and Taskix Sync, then reload the vault'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "check" -d 'Check automatic tracking policy without opening storage'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "delete" -d 'Delete the Project, its work, and its entire generated document directory'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "register" -d 'Register a Project using its root directory and Git identity when available'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "mv" -d 'Rebind an existing Project after moving its workspace; preserve its ID and work'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "merge" -d 'Combine duplicate Projects with the same Git origin and preserve their work'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "list" -d 'List unarchived Projects, or archived Projects with --archived'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "show" -d 'Show a Project\'s identity, root directory, and archival state'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "archive" -d 'Archive a Project after all of its Jobs are closed'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from project" -f -a "unarchive" -d 'Restore an archived Project to the active project views'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "followup" -d 'Resume a pending Job with a supplemental user prompt'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "submit" -d 'Submit an ACTIVE Job for review once all non-cancelled Tasks are DONE'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "approve" -d 'Record human acceptance of a Job awaiting review'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "reject" -d 'Return a Job awaiting review to ACTIVE, preserving its Tasks'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "delete" -d 'Delete the Job, its Tasks, and their Plan documents'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "create" -d 'Create a Job with a title and acceptance goal in the selected Project'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "update" -d 'Change a Job\'s display name, title, acceptance goal, or original prompt'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "list" -d 'List Jobs, optionally filtered by Project, status, or date'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "show" -d 'Show a Job\'s goal, status, and lifecycle metadata'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "cancel" -d 'Cancel a Job and its unfinished Tasks after their leases have been released'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "archive" -d 'Archive a closed Job and move its document to the archive'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from job" -f -a "unarchive" -d 'Restore an archived Job document without changing its completion status'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "add" -d 'Add a Task to a Job and create its note without publishing a Plan'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "update" -d 'Change a Task\'s display name, title, or board position'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "list" -d 'List Tasks, optionally filtered by Job, Project, status, or readiness'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "show" -d 'Show a Task\'s status, dependencies, Plan reference, and current lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "depend" -d 'Add a prerequisite Task in the same Project before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "undepend" -d 'Remove a prerequisite Task before execution has started'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "claim" -d 'Acquire a planning lease using --executor and --session'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "start" -d 'Begin execution with the current lease, a published Plan, and DONE prerequisites'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "heartbeat" -d 'Renew a Task lease using its owning session and lease token'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "release" -d 'Release ownership and mark the Task BLOCKED with a handoff reason'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "block" -d 'Mark a Task BLOCKED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "wait" -d 'Mark a Task `WAITING_USER` with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "fail" -d 'Mark a Task FAILED with a reason and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "done" -d 'Mark an EXECUTING Task DONE and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "cancel" -d 'Cancel a Task and release its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "retry" -d 'Return a FAILED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from task" -f -a "reopen" -d 'Return a DONE or CANCELLED Task to TODO so it can be claimed again'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from plan" -f -a "create" -d 'Publish a Plan from --body or --file while holding the Task lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from plan" -f -a "revise" -d 'Replace the Plan body in the same Task note while holding its lease'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from plan" -f -a "show" -d 'Show the current Plan\'s metadata and absolute file path for a Task'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from routing" -f -a "metrics" -d 'Inspect optional decision statistics without loading the task database'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from routing" -f -a "snapshot" -d 'Refresh leases and Issue edits and return bounded prompt routing context'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from routing" -f -a "candidates" -d 'Read bounded ACTIVE and `PENDING_REVIEW` Jobs and their Tasks by exact Project ID'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from routing" -f -a "revision" -d 'Read only identity and lifecycle fields by exact Job ID'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "record" -d 'Record visible user/assistant messages from a JSON array in the session Job'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "stop" -d 'Acknowledge turn completion without starting new work'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "session-start" -d 'Recover the session\'s Tasks blocked by interruption or lease expiry into planning'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "pre-compact" -d 'Submit staged Memory sources before compacting the current session'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "session-end" -d 'Submit staged Memory sources and release active Task leases'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "interrupt" -d 'Release an interrupted session\'s Task leases while preserving its Plans'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from hook" -f -a "heartbeat" -d 'Renew all active Task leases owned by the session'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from event" -f -a "policy" -d 'Inspect or configure automatic Taskix-owned event retention'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from event" -f -a "maintain" -d 'Preview historical payload compaction and optional age-based pruning'
complete -c taskix -n "__fish_taskix_using_subcommand help; and __fish_seen_subcommand_from event" -f -a "list" -d 'List events after a sequence cursor, optionally filtered by Job and limited in count'
