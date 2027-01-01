# Task states and next steps

[Chinese reference](./task-states.md) · [Receipts and verification](../adr/0001-receipt-vs-verification.md) · [Rechecking at commit](../adr/0002-recheck-at-commit.md)

Start with `pikanix task show TASK`. Read `Status`, `Handoff` and the last attempt. Use `pikanix action show TASK ACTION` for the receipt and verification. The CLI derives state from structured records. Free text cannot establish an outcome.

## Task status

[Task::status](../../src/domain/task.rs) checks closure first, then the pause flag, then the latest action.

| Status | What happened | What to do next |
| --- | --- | --- |
| `Created` | The task exists with no action yet. | Review the scope and decide whether to start the first action. |
| `InProgress` | A manual action has intent but no receipt. | Inspect the original job before recording the receipt. Do not start it again. |
| `NeedsReview` | A receipt lacks verification, or a managed operation has no receipt. | For a manual receipt, record the check with `action verify`. For managed work, inspect the original operation. If the executor is gone, use `task handoff` before `capability reconcile` as directed by `task show`. Never replay an uncertain operation. |
| `Retryable` | Verification found that the action did not run (`not-run`). | Only this result permits `action retry`. Keep the logical action ID. |
| `Failed` | Verification failed. | Inspect `action show` for partial effects before deciding how to recover. |
| `ReadyForAcceptance` | The latest action passed verification. | Check the task's acceptance criteria before `task complete TASK --through ACTION --evidence NOTE`. |
| `Paused` | `task revoke` paused the task and advanced its handoff counter. | Use `task resume TASK --after CURRENT_COUNTER`. Earlier approvals stay invalid. |
| `Completed` | The owner accepted the work and closed the task. | Read the history with `task show` or `action show`. |
| `Cancelled` | The task was cancelled and is read-only. | Review the history. Cancellation does not undo external effects. |

## Action step

[Step](../../src/domain/action.rs) describes one attempt. Verification requires a receipt for that attempt.

| Step | Evidence | Meaning |
| --- | --- | --- |
| `AwaitingReceipt` | No receipt | The outcome is unknown. An outstanding managed attempt puts the task in `NeedsReview`. |
| `NeedsReview` | Receipt, no verification | The recorded claim still needs a check. |
| `Verified` | Successful verification | The action passed its check. The owner still decides on task acceptance. |
| `Failed` | Failed verification | Check for effects that may need separate handling. |
| `NotRun` | Verified non-execution | This is the only step that permits a retry. |

## Check group progress

In `pikanix plan report --last --json`, `progress` holds counts and `steps[].progress` describes each step. [The report](../../src/cli/plan/history.rs) uses the first matching row below. Both the report and the workbench show the same `Next for task` command.

| Value | Condition | Next step |
| --- | --- | --- |
| `verified` | The group's managed action passed verification. | Inspect the original action. A verified check may still report a problem. |
| `pending` | The task is `Created` and has no planning agent. | Resume the original group with `plan resume GROUP`. Authorization still applies. |
| `closed_without_verification` | The task was completed or cancelled without that verification. | Read the history. Leave the task closed. |
| `blocked` | All remaining cases, including paused, assigned, active, failed or uncertain work. | Inspect the task and follow its next command. Automatic continuation stops here. |

A blocked group requires a decision. `plan resume` will not silently switch to an older group.

## The planner's next step

[Next](../../src/application/plan.rs) guides previews and execution. [The CLI](../../src/cli/task.rs) turns it into a command for the selected task. `pikanix status --next` prints that command on its own.

| Next | When it applies | Meaning |
| --- | --- | --- |
| `Run` | Created | The operation can be considered for dispatch after the required checks and approval. |
| `Stopped` | Paused or closed | Resume a paused task with its current handoff counter, or inspect closed history. |
| `Manual` | The remaining task has no managed last action. | Follow the manual instructions in `task show`. |
| `Review` | Managed action ready for acceptance | Check the original evidence against the acceptance criteria. |
| `Reconcile` | Managed task in `NeedsReview` with no current executor | After handoff, check permission and reconcile the original job without replay. If the outcome is still unknown after a check, inspect the record. |
| `Inspect` | Other managed cases | Inspect the original job and receipt first. |

See [minimal checks](../design/minimal-checks.en.md) for a four-state walkthrough.
