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
`session_id`. For intake and discussion selection, also pass the hook's `turn_id` as a
separate field. Supply a dot-separated `method` and a `params` object, for example
`{"method":"job.status","params":{"job_id":"JOB_ID"},"cwd":"/absolute/worktree","session_id":"HOST_SESSION"}`.
The host supplies the executor, session and current lease. Pass numbers, arrays,
booleans and text as JSON values. If the tool or service is unavailable, report the failure to the user.

On native hosts, prefer the [workflow methods](references/commands.md#jobbegin).
Use the routed Project and current turn. Each method checks path policy.

For a delegated Task, follow [cross-session assignments](references/workflow.md#cross-session-assignments)
before ordinary intake. Fetch the actual assignment if the host only notifies
you of a pending message. Use `task.accept` for the verified target, then
continue at step 2 with your own lease.

1. Resolve ownership, Issue and review policy. Use `job.begin` for new work,
   `job.supplement` for related PENDING_REVIEW work or `job.resume` for an
   ACTIVE Job. Include known tasks and dependencies. The service binds
   discussion and claims any selected Task. Resolve `needs_decision` before
   continuing.
2. Review the proposed or existing Plan. Call `task.launch` with its reviewed
   text or version and hash. Execute only after receiving `EXECUTING`.
3. Verify acceptance. Use `task.finish` with concrete evidence. It assesses
   outcome and final review policy together. Supply missing judgments on
   `needs_decision`. Set `assessment.outcome` to `"ready"` only after verification.
   For the final Task include the whole Job's `assessment.review_policy`.
   Keep approval separate.

Use the latest returned revisions. Skip redundant reads and classifiers.
For other consecutive calls needing no intervening decision, you must use
[batch](references/commands.md#batch) in groups of up to 32. On an explicit
unknown-method response, follow the individual commands in the reference.
After a timeout, reconcile the original operation before issuing another write.

On other hosts, use their native `taskix` tool when available. Use the CLI
examples on shell-only hosts. Read the [command reference](references/commands.md)
when creating work or changing state.
