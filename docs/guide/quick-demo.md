# Try PikaNix in a terminal

On a checkout with Nix flakes enabled, run:

```sh
nix run .# -- plan check --preview
```

The preview lists the scope and current permission for three checks: system generations, failed system services and disk space. It works without a model or executor. It creates no tasks and collects no diagnostic results.

## What recovery evidence looks like

In the [UEFI acceptance VM](../../nix/boot-test.nix), a user saves a baseline and verifies a candidate after reboot. The administrator then approves restoring the former boot target. After a separate boot, the user verifies again under the original baseline. Here is an excerpt of the fields asserted by that test:

```text
After booting the candidate:
  Booted: match
  Running: match
  Running vs baseline: different

After restoring and booting the former system:
  Booted: different
  Running vs baseline: match
```

In both results the boot match is relative to the candidate. The running baseline match compares the observed path with the pre-change system. Application data and service health require their own evidence. Unavailable observations stay unknown.

## Reopen the work

Run `pikanix tui --once --plain` to print saved checks and tasks, newest first. Either flag also works alone. This view needs no terminal, model or executor. On first use it suggests `pikanix plan check --preview` without creating a state directory.

The workbench uses plain text without color or box drawing. On an 80-column terminal, `|` marks a continuation of descriptive text. Copy a recovery command as one line, even if the terminal wraps it visually.

To browse registered operations, press `o` in the workbench and choose a number. For a single frame use `pikanix tui --operations` or `pikanix tui --preview nix.store-space@1`. The preview shows the scope, effect, NixOS access and manual preference. It grants no permission and runs no operation.

Run `pikanix tui` in an interactive terminal with PikaNix on the PATH. Select a task, check group or tracked change by its menu number. The workbench shows the saved observations and can open the existing review to continue the selected group. Review and approval still use the current policy. Press Enter at the main menu to exit. The underlying records remain available to the CLI.

Press `r` at the main menu to review the three system checks, or after previewing a supported check to review it individually. [Program origin](./diagnostics.md#核对系统程序来源) is preview-only in the workbench. Use a manual task and approve its exact program list at the CLI. Confirm creating or resuming the group before answering any approval requests. Each answer applies to one task on the displayed baseline. Skipped steps stay pending. Reopen the same selection to finish them. For a read-only frame, use `pikanix tui --review`.

Select an unstarted, owner-managed task outside a group to review an exact plan operation. Press `r` to request execution and confirm saving its result. A standing rule can allow execution without a second prompt. Use `pikanix tui --review 1` to inspect task 1 without submitting it. For a missing receipt, follow the original task's handoff and reconciliation instructions. Tool trials and service restarts keep their dedicated CLI paths.

See the [diagnostics guide](./diagnostics.md) for configuring the module and the [change guide](../system/changes.md) for tracking a real update. To replay the UEFI demonstration in a disposable guest, use `nix build .#boot-test --no-link -L` on a builder with KVM.
