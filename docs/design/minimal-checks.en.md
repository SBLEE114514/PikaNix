# Minimal checks

[Chinese checklist](./minimal-checks.md) · [Implementation status](../status.md) · [Task states](../reference/task-states.en.md)

Use this checklist to verify a small change or check your reading of the code. The first two examples need Rust and Cargo. Cached dependencies let you run offline, without Nix or administrator access.

## Five-minute check

Run these commands from the repository root.

```sh
cargo build --locked
p=./target/debug/pikanix
"$p" plan check --preview
"$p" status
```

The preview shows scope and permission without creating tasks. Neither command creates a state directory on a fresh account. If the preview shows `NixOS: unknown`, check the module configuration and permissions for your UID. You can still inspect the scope without a configured module.

## Fields to inspect

| Command after `pikanix` | Look for | Expected result | When evidence is missing |
| --- | --- | --- | --- |
| `plan check --preview` | Three names, scopes, effects, `NixOS` and `Manual` | All three scopes and permission lines appear. | `unknown` means the permission could not be checked. No diagnostics ran. |
| `status` | Latest check group and executor socket | A fresh account shows `No saved checks`. Otherwise you can review saved progress. | `blocked` calls for a human decision. |
| `plan report --last --json` | `progress` counts for `verified`, `pending`, `blocked` and `closed_without_verification` | Exit 0 and a parseable report. | Without a saved group the command exits nonzero and writes no report. |
| `task show N` | `Status`, `Handoff` and any `Attempt` lines | The record agrees with the [state table](../reference/task-states.en.md). | For `NeedsReview`, inspect the original work. Never replay it. |
| `action show N ACTION` | `Source`, `Receipt` and `Verification` | Verification refers to the receipt from the same attempt. | `Receipt: Unknown` with `Verification: none` still requires review. |

## Walk through four states

The subshell creates manual records in a temporary directory. It leaves your usual state untouched and runs no build job. Expect `InProgress → NeedsReview → ReadyForAcceptance → Completed`.

```sh
(
  set -eu
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  id=$("$p" task create --goal "Check task states" --scope ./ --constraint "Local only" --acceptance "Reach all four states")
  "$p" action begin "$id" build --capability project.build --capability-version 1 --baseline rev-1
  "$p" task show "$id" | grep -F InProgress
  "$p" action receipt "$id" build --attempt 1 --outcome succeeded --evidence job-1
  "$p" task show "$id" | grep -F NeedsReview
  "$p" action verify "$id" build --attempt 1 --outcome succeeded --evidence check-1
  "$p" task show "$id" | grep -F ReadyForAcceptance
  "$p" task complete "$id" --through build --evidence accept-1
  "$p" task show "$id" | grep -F Completed
)
```

For a negative check, move the `action verify` line before `action receipt` and run the whole block again. Expect `missing receipt`.

## Choose tests for the change

| Area | Start with |
| --- | --- |
| States, receipts and verification | `cargo test --test progress_cli` |
| Approval, handoff and revocation | `cargo test --test authority_cli` |
| Plans, previews and workflows | `cargo test --test plan_cli` |
| Executor and policy decisions | `cargo test --test executor_cli --test policy_cli` |
| Module options and assertions | `nix flake check` runs without booting a VM. |
| Before a release | Also run the four [VM tests](../status.md#验证入口). |

## Three distinctions to remember

1. [Blocked work](../reference/task-states.en.md#check-group-progress) needs a decision. Its outcome may still be unknown.
2. `Verified` covers one action. Acceptance requires checking the task criteria and running `task complete`.
3. `Recorded` returns a verified result already saved for the same logical action. It provides no evidence of a new execution.
