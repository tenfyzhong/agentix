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
`args` as individual strings, the current absolute worktree path as `cwd`, and
the Taskix hook's session ID as `session_id`. For discussion selection also
supply the current `turn_id` from the hook. If the tool or service is unavailable,
report that instead of invoking Taskix or its decision helpers in a shell.
On other hosts use their native `taskix` tool when available, or `taskix --json`.
Read the [command reference](references/commands.md) when creating work or changing state.
