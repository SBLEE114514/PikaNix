# Managed capabilities

[Chinese registry](./capabilities.md) · [Task states](./task-states.en.md) · [Implementation status](../status.md) · [Versions and compatibility](./compat.md)

This page translates the [authoritative capability registry](./capabilities.md). Each `name@version` has one exact task scope. Use the scope with `--scope` when you create a task. Listing a capability grants no permission. Programs running under the same UID share a trust boundary.

All module options below are under `services.pikanix`. UID lists start empty. Enabling the module alone installs the CLI with a policy that denies all calls.

## Eleven managed capabilities

### Read-only system checks

| Capability and version | Task scope | Effect | Limits and unknowns | Module options | Guide |
| --- | --- | --- | --- | --- | --- |
| `nixos.current-system@1` | `nixos:current-system` | Read and verify the NixOS Store path targeted by `/run/current-system`. | This identifies the running system. Configuration sources, the next boot and service health remain unverified. | `readers` | [Managed execution](../system/execution.md) |
| `nixos.program-origin@1` | `nixos:program-origin` | Identify the Store output behind each of 1–8 administrator-selected programs in the running system’s `sw/bin`. Check for that exact path in the same system’s published package list. | Requires explicit task approval. Preview only in the workbench. Never runs the program. An unavailable or invalid list leaves membership `unknown`. The installer, source and build inputs remain unverified. | `programOriginReaders` and `originPrograms` | [Program origin](../guide/diagnostics.md#核对系统程序来源) |
| `nixos.system-generations@1` | `nixos:system-generations` | Compare `/run/booted-system`, `/run/current-system` and `/nix/var/nix/profiles/system`. For readable, supported systemd-boot entries, check the EFI one-shot choice before an exact `loader.conf` default. | Firmware choices, the actual boot partition and manual overrides remain uncertain. The next boot is `unknown`. If the EFI partition is inaccessible, `candidate` and `boot_entry` are `null`. The system profile cannot stand in for a boot entry. | `generationReaders` | [Diagnostics](../guide/diagnostics.md) |
| `systemd.failed-services@1` | `systemd:failed-services` | Count failed system services at the first query. Show up to ten safely identified units with `Result`, `NRestarts` and `ExecMainExitTimestamp` (Unix seconds). | Missing values stay `unknown`. A change of state suppresses the count and timestamp for that unit. Reads no journal, configuration contents or process arguments. Discards unit descriptions. | `serviceReaders` | [Diagnostics](../guide/diagnostics.md) |
| `systemd.critical-services@1` | `systemd:critical-services` | Query up to eight exact `.service` units chosen by the administrator, including units outside the failed list. | Reads only `Id`, `LoadState`, `ActiveState` and `SubState`. No logs, configuration contents, process arguments or application health checks. Wildcards and uninstantiated templates are unsupported. Select explicitly with `plan check systemd.critical-services@1`. Excluded from default checks, model suggestions and external proposals. | `criticalServiceReaders` and `criticalServices` | [Critical services](../guide/diagnostics.md#检查指定的关键服务) |
| `nix.store-space@1` | `nix:store-space` | Report total and user-available space for `/` and `/nix/store`, flag less than 10% available, and estimate allocated Store blocks. Count distinct Store targets of persistent roots under `/nix/var/nix/gcroots`. | Capacities may overlap. The block scan counts hard links once and skips symlink targets (300,000 entries, 32 levels, one second). Two root scans allow 4,096 entries and 16 levels each within 250 ms total. Incomplete counts stay `gc_roots=unknown`. No GC. Always `reclaimable=unknown`. | `spaceReaders` | [Diagnostics](../guide/diagnostics.md) |

The default `pikanix plan check` runs `nixos.system-generations@1`, `systemd.failed-services@1` and `nix.store-space@1` in that order.

### Local build

| Capability and version | Task scope | Effect | Limits and unknowns | Module options | Guide |
| --- | --- | --- | --- | --- | --- |
| `nix.build-probe@1` | `nix:probe` | Ask the local Nix daemon to realise the module's [fixed probe derivation](../../nix/probe.nix). Verify the output, its Store validity, the producing derivation and the entire file contents. Nix may reuse a valid output. | The probe uses only `/bin/sh` and its built-in `printf` in the sandbox. The executor accepts no source code, path arguments, flake URLs, commands or environment settings. User projects are outside this scope. | `builders` | [Managed execution](../system/execution.md) |

### Tool trials

| Capability and version | Task scope | Effect | Limits and unknowns | Module options | Guide |
| --- | --- | --- | --- | --- | --- |
| `nix.try-jq@1` | `nix:try-jq` | Filter a built-in JSON sample with jq. Expect `pika`. | The program, arguments and input are fixed. The sandbox mounts dependencies read-only, excludes project and home directories and has no external network. Failure to establish it stops the trial. | `tryJqUsers` | [Tool trials](../guide/environments.md) |
| `nix.try-ripgrep@1` | `nix:try-ripgrep` | Search built-in text with ripgrep. Expect `2:ready: pika`. | Same sandbox. All trials are excluded from default checks, model suggestions and external proposals. | `tryRipgrepUsers` | [Tool trials](../guide/environments.md) |
| `nix.try-yq-go@1` | `nix:try-yq-go` | Read `.service.port` from a built-in YAML sample. Expect `8080`. | Same offline sandbox, separate opt-in UID list. The trial name is `yq-go` and the binary is `yq`. | `tryYqGoUsers` | [Tool trials](../guide/environments.md) |

### Controlled repair

| Capability and version | Task scope | Effect | Limits and unknowns | Module options | Guide |
| --- | --- | --- | --- | --- | --- |
| `systemd.restart-user-service@1` | `systemd:restart-user-service` | Restart one preconfigured **user** service. Use `try-restart` when running or `restart` when failed, both with `--job-mode=fail`. Record states and `InvocationID` before and after. Success requires an active service with a new instance. | Each call needs separate approval bound to the task, handoff, running system and unit. No standing allow, plans, workflows, external proposals or second restart in the same task. The failed system service list cannot select a system-wide restart. | `restartUsers` and `restartUnit` | [Restart approval](../guide/diagnostics.md#单独批准重启) |

## Administrator operations

These separate, opt-in module features bypass the user task interface and are excluded from the registry. Enabling a feature without the required settings triggers module assertions.

| Entry | Effect | Module options | Guide |
| --- | --- | --- | --- |
| Temporary activation and runtime rollback | Build a fixed candidate, switch temporarily and separately approve rollback or reconcile an interruption. Keep a separate host journal. | `activationOwners` | [Activation](../system/activation.md) |
| Boot entry changes and recovery | Persist or restore the default boot entry on supported UEFI and systemd-boot hosts without rebooting. | `bootOwners`, also listed in `activationOwners` | [Boot entries](../system/boot.md) |
| System output declarations | Publish selected package, service and boot declarations with a system output for offline comparison. | `declarations.enable` and `declarations.lockSha256` | [Read declarations](../system/changes.md#从本机系统产物读取声明) |

The `pikanix activation` and `pikanix activation boot` commands require both real and effective UID 0 locally. The user executor exposes no privileged execution, activation or boot interface. The module configures no sudo access, setuid binary or Nix `trusted-users`.

## Authorization for each operation

At commit time the executor checks the user, task, exact scope, execution instance, handoff counter, input baseline, time limit and current running system again.

1. The module must allow this UID to use the capability.
2. The task must match the capability and remain active under the current executor.
3. User policy and the required approval must allow this call. `deny` takes priority over `ask`, then `allow`. With no matching rule, ask.
4. The handoff counter, input baseline and running system must still match the approval.
5. The request must be within its time limit. CLI and executor must agree on the account, state directory and protocol.

Use `pikanix policy explain TASK NAME --version VERSION` to inspect matching rules. It reserves no execution rights.

## Maintaining this translation

Update the [Chinese registry](./capabilities.md) and related guides with any change to a name, version, scope, effect or module option. Check both versions against `pikanix capability list` and `nix flake check`. See [compatibility](./compat.md) for upgrade and rollback limits.
