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
separate field. Supply a dot-separated `method` and a `params` object, for example
`{"method":"project.check","params":{},"cwd":"/absolute/worktree","session_id":"HOST_SESSION"}`.
The host supplies the executor, session and current lease. Pass numbers, arrays,
booleans and text as JSON values. If the tool or service is unavailable, report the failure to the user.

Publish a drafted Plan with `{"method":"plan.create","params":{"task":"TASK_ID","body":"Plan text"}}`.
Use `file` only for an existing readable file. After publication succeeds, call
`{"method":"task.start","params":{"id":"TASK_ID"}}`.

On other hosts, use their native `taskix` tool when available. Use the CLI
examples on shell-only hosts. Read the [command reference](references/commands.md)
when creating work or changing state.
