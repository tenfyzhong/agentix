---
name: taskix-manager
description: Manage Taskix issues, milestones, jobs, tasks, and boards.
---

# Taskix Manager

Before any tracked work, read [the complete Taskix workflow](references/workflow.md).
Follow its routing, ownership, Plan, dependency, review, document, and lifecycle
rules. This reference is mandatory for every host; do not replace it with a
shortened workflow.

In Codex, use the bundled Taskix MCP tool for all agent Taskix operations. Pass
the current absolute worktree path as `cwd` and the hook's session ID as
`session_id`. For discussion selection, also pass the hook's `turn_id` as a
separate field. Begin `args` with the subcommand and pass each argument as a
string, for example `"args": ["project", "check"]`. The MCP tool requests JSON and
supplies the session, executor, and current lease. Leave `--json`, `--session`,
`--executor`, `--lease-token`, and `--actor` out of `args`, including their values.
If the tool or service is unavailable, report the failure to the user.

Publish a drafted Plan directly with `["plan", "create", "TASK_ID", "--body", planText]`.
Use `--file` only for an existing readable file. After a failed Plan write,
correct the input and publish successfully before calling `task start`.

On other hosts, use their native `taskix` tool when available. Use the CLI
examples on shell-only hosts. Read the [command reference](references/commands.md)
when creating work or changing state.
