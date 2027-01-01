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

To browse registered operations, press `o` in the workbench and choose a number. For a single frame use `pikanix tui --operations` or `pikanix tui --preview nix.store-space@1`. The preview shows the scope, effect, NixOS access and manual preference. It grants no permission and runs no operation.

Run `pikanix tui` in an interactive terminal with PikaNix on the PATH. Select a task, check group or tracked change by its menu number. The workbench shows the saved observations and can open the existing review to continue the selected group. Review and approval still use the current policy. Press Enter at the main menu to exit. The underlying records remain available to the CLI.

See the [diagnostics guide](./diagnostics.md) for configuring the module and the [change guide](../system/changes.md) for tracking a real update. To replay the UEFI demonstration in a disposable guest, use `nix build .#boot-test --no-link -L` on a builder with KVM.
