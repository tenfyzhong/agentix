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

On native hosts, after discussion selection use [job.begin](references/commands.md#jobbegin)
to create a new Job with one independent Task and claim it for planning.
Pass the guarded `job.create` fields in `params.job` and the Task title and name
in `params.task`. Continue from `result.task` without repeating the claim.
For other consecutive service operations that need no intervening decision,
you must use one [batch](references/commands.md#batch) per group of up to 32.
Keep tracking checks, classifiers and any required review separate.

After claiming a Task, check `current_plan` in the claim result or in
`task.show`. If it is null, publish the first Plan with
`{"method":"plan.create","params":{"task":"TASK_ID","body":"Plan text"}}`.
Otherwise, review the existing Plan with
`{"method":"plan.show","params":{"task":"TASK_ID"}}`. Reuse it if it still fits,
or publish changes with `plan.revise` using the same parameters as `plan.create`.
Use `file` only for an existing readable file. Once the Plan is ready and its
Task's prerequisites are DONE, call `{"method":"task.start","params":{"id":"TASK_ID"}}`.

On other hosts, use their native `taskix` tool when available. Use the CLI
examples on shell-only hosts. Read the [command reference](references/commands.md)
when creating work or changing state.
