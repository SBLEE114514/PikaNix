<p align="center">
  <a href="./docs/assets/pikanix-icon.svg">
    <img src="./docs/assets/pikanix-fruit-banner.png" width="100%" alt="PikaNix — Built to evolve. Designed to recover.">
  </a>
</p>

<p align="center">
  <strong>English</strong> · <a name="中文简介" href="./README.zh-CN.md">简体中文</a>
</p>

## Try the CLI

Try this 60-second demo of the development preview from the repository root on `x86_64-linux`. You need Rust 1.89+ and Cargo. The first build may take longer.

```sh
cargo run --quiet --locked -- plan check --preview
```

On a fresh account without a configured NixOS policy, the command prints the following output.

```text
Preview only. No tasks created, permissions granted or checks run.
Running this check would create 3 new owner tasks.
Read-only. Results would be saved locally.
Access and approval are checked again at execution.
nixos.system-generations@1   nixos:system-generations
  Compare the booted system, running system, system profile and next boot
  | evidence
  NixOS: unknown   Manual: ask
systemd.failed-services@1   systemd:failed-services
  List failed system services and bounded status codes without journal contents
  NixOS: unknown   Manual: ask
nix.store-space@1   nix:store-space
  Check disk space, estimate Store usage and count GC roots without cleanup
  NixOS: unknown   Manual: ask
To choose one check instead, pikanix plan check --pick needs an interactive terminal and the local executor. Check the executor with pikanix status --all.
```

`NixOS: unknown` means the CLI could not verify system permission. `Manual: ask` means your local policy calls for confirmation. Execution still requires system permission. Your settings may differ. The preview runs no checks and creates no state directory.

<p align="center">
  <a href="#try-the-cli">Quick start</a> ·
  <a href="#check-your-system">System checks</a> ·
  <a href="#plans-and-recovery">Recovery</a> ·
  <a href="#design">Design</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#documentation">Guides</a>
</p>

### More ways to try PikaNix

With Nix flakes enabled, run `nix run .# -- plan check --preview` from this checkout to see the three default checks and their permissions. For an example of the evidence left by a reboot and recovery, see the [quick demo](./docs/guide/quick-demo.md).

Open the task workbench with `pikanix tui` in an interactive terminal. It can reopen saved work and review the next operation without a model.

From the repository root, use Rust 1.89+ and Cargo to inspect a system check. This works without a running executor or a change to your NixOS configuration.

```sh
cargo build --locked
./target/debug/pikanix status
./target/debug/pikanix plan check --preview
./target/debug/pikanix capability list
./target/debug/pikanix capability show nixos.system-generations
```

`plan check --preview` shows the three default checks, what they read and which permissions apply. Add `--reuse` to see whether a matching unfinished check exists. Neither preview contacts the executor.

`status` shows saved progress, system permissions for your account and the local executor socket. Use `status --all` to see individual permissions and manual preferences. Read `Scope`, `Effect` and `Authorization` in `capability show` to see what the generation check covers. **These commands leave your records unchanged and run no system checks.** You can also run `plan history`, `task list` and `policy list` on a fresh account without creating a state directory.

| What you want to do | Where to start |
| --- | --- |
| Create an editable plan in a temporary directory | [Preview a saved plan](#preview-a-saved-plan) |
| Check a configured machine now | [Run the interactive checks](#check-your-system) |
| Return to an interrupted operation | [Find the original task](#plans-and-recovery) |

<a name="example"></a>

### Preview a saved plan

Create three read-only tasks and inspect their plan in a fresh temporary directory. The example stops before approval or execution. It leaves the records there and prints the path to the saved plan on the last line.

```sh
(
  set -eu
  umask 077
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  draft="$XDG_STATE_HOME/plan.json"
  "$p" plan create --read-only nixos.system-generations@1 \
    systemd.failed-services@1 nix.store-space@1 > "$draft"
  "$p" plan show "$draft"
  "$p" task list
  printf '%s\n' "$draft"
)
```

Each task should show `Created`. Without a configured module you may see `System: blocked or unavailable`. You can still inspect the scope and approval requirements. To revisit this example, set `XDG_STATE_HOME` to the directory containing the printed plan in a separate shell.

<details>
<summary>Record a manual build, verification and artifact reference</summary>

This example uses sample evidence supplied by the task owner. It records a build without starting one or opening the report. A manual retry requires verified non-execution of the previous attempt.

```sh
(
  set -eu
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  id=$("$p" task create --goal "Build this project" --scope "./" \
    --constraint "Keep source code local" --acceptance "Tests pass")
  "$p" action begin "$id" build --capability project.build --capability-version 1 --baseline rev-42
  "$p" action receipt "$id" build --attempt 1 --outcome succeeded --evidence job-17
  "$p" artifact add "$id" report --action build --attempt 1 --version 1 \
    --reference report-17 --retain-until 2000000000
  "$p" action verify "$id" build --attempt 1 --outcome succeeded --evidence tests-17
  "$p" task complete "$id" --through build --evidence review-17
  "$p" task show "$id"
)
```

</details>

<a name="nixos-prototype"></a>

## Check your system

**Does this machine need attention?** After [configuring diagnostic permissions](./docs/guide/diagnostics.md), run `pikanix status --ping` to check whether your executor responds. If you have access to only some checks, use the suggested command. With all three enabled, run the following in an interactive terminal. The remaining examples assume `pikanix` is on your `PATH`.

```sh
pikanix plan check
```

The CLI checks **system generations**, **failed system services** and **disk space** in order. When prompted, type `yes` to approve one task or press Enter to skip it. A standing rule may already allow a check. Skipped or blocked checks show `Unknown` and the other checks continue. For disk space alone, run `pikanix plan check nix.store-space@1`.

To check only failed services, run `pikanix plan check --pick` and select that entry. The CLI offers to resume the latest matching unfinished single-check group or create a new one. Confirming the group can start the check immediately if a standing rule or valid task approval covers it. Otherwise the CLI asks for approval if required.

To return to a particular group, including a multi-step check, find its number with `pikanix plan history`. Use `pikanix plan resume GROUP` to continue it or `pikanix plan report --check GROUP` to review its saved results.

Read **Saved findings** for the selected checks. The lines compare boot targets with the running system, count failed services and flag filesystems with less than 10% available. A verified check can still report a problem. `pikanix status` shows the latest saved findings without rerunning the checks.

> [!NOTE]
> By default, `plan check` saves a new group of tasks, approvals and results locally. Add `--reuse` to look for an unfinished group with the same steps in the same order. The checks leave services, boot settings and files in the Nix Store unchanged.

After an interruption, use **`pikanix plan resume`** to continue the latest unfinished group. Once you confirm, only unstarted owner-managed tasks are eligible. Each still needs authorization. Verified results stay as recorded. Use `pikanix plan history` to find other groups or `pikanix plan report --last` to view the latest group offline. Local tools can use [`pikanix plan report --last --json`](./docs/guide/diagnostics.md#本地脚本读取检查摘要) to read progress and findings without service names, paths or receipt text.

To [save a routine](./docs/guide/plans.md#保存一次常用检查), run `pikanix workflow register daily@1 --from-check 3` with the number of an ordinary check. Next time, use `pikanix workflow check daily@1` to review a matching unfinished group or confirm a new one. The workflow stores only the ordered steps and dependencies.

### Compare system changes

- **Before building** · Compare packages, system services and boot settings with `pikanix plan preview --config base-config.json new-config.json`. The [export guide](./docs/system/changes.md#在构建前查看配置声明) uses the flake’s `lib.preview` function.
- **Before a change** · Use `pikanix plan preview current.json candidate.json` to see which Store paths were added or removed across [two Nix closure exports](./docs/system/changes.md#变更前预览和变更后对比).
- **From local builds** · If both systems [publish declarations](./docs/system/changes.md#从本机系统产物读取声明), run `pikanix plan preview --from-store OLD_SYSTEM NEW_SYSTEM` with the full Store paths. After verification, `pikanix plan diff 1 2 --from-store` compares declared revisions, lock digests and relevant service changes for those check groups.
- **After a change** · Run a fresh `pikanix plan check`, then use `pikanix plan diff --last` to compare the latest two groups. Add `--candidate candidate.json` to see whether the booted and running systems match the candidate.
- **Same scope as last time** · If other checks ran in between, use `pikanix plan diff --previous` to compare the latest created check with the newest earlier ordinary check that has exactly the same ordered steps. Add a group number, such as `pikanix plan diff --previous 3`, to anchor on that check. `--last` still compares the two most recently created groups.
- **Where a program comes from** · Run `pikanix env which rg` to see the first `rg` on this terminal's PATH, its resolved path and any Nix Store entry, without running it. To explain a closure export, run `pikanix plan why candidate.json --program rg` or pass an exact path with `pikanix plan why candidate.json /nix/store/0123456789abcdfghijklmnpqrsvwxyz-ripgrep-14.1.1`. The chain only describes references inside that export.

To resume after a reboot, save a baseline with `pikanix plan track candidate.json`, then run `pikanix plan verify` on the next boot. Use `plan verify --live` after a temporary switch. If you completed verification before restoring the system on the same boot, run `plan verify --recovery`. After an emergency rollback with missing observations, follow the instructions for a separate check. The [tracking guide](./docs/system/changes.md) explains how to read the boot, runtime and service evidence.

A service can stop without appearing on the failed list. With [critical services configured](./docs/guide/diagnostics.md#检查指定的关键服务), use `pikanix plan track --critical candidate.json` to include them in every verification. `running -> inactive` describes what systemd observed. Application health still needs a separate check.

If both systems publish declarations, use `pikanix plan preview --change 1 --from-store` to compare the original observed system with the proposed candidate. Use your baseline check number in place of `1`.

Run `pikanix plan report --change 1` to review one change across runtime trials, reboots and recovery checks. Add `--from-store` to compare declarations still available locally, or use [`--json` for a local script](./docs/system/changes.md#用脚本回看一次变更). Both use saved observations without rerunning checks.

> [!WARNING]
> Administrator actions default to off. Add `--preview` to any `activation prepare` or rollback preparation command to see the impact before saving a request. [Runtime activation](./docs/system/activation.md) changes the running system immediately. [Changing the boot default](./docs/system/boot.md) writes the system profile and EFI partition on supported systemd-boot machines. It never requests a reboot. Both can run privileged scripts. Each change and rollback requires separate approval. Administrators can run [`pikanix activation recovery`](./docs/system/activation.md#查找回退目标) to check the latest runtime and boot recovery options without saving a request.

### Try a tool

With [tool trials enabled](./docs/guide/environments.md), run `pikanix env try jq`, `pikanix env try ripgrep` or `pikanix env try yq-go` in a terminal. An offline sandbox runs a built-in example. The result includes a command for opening your own ordinary shell with that exact tool.

For yq-go, an administrator must add your UID to `services.pikanix.tryYqGoUsers`. To read a saved yq-go declaration, the trusted configuration must also set `includeYqGo = true` when calling `lib.environment`. [Adopting declarations](./docs/guide/environments.md#由配置采用声明)

In a terminal in your configuration directory, run `pikanix env keep 1`, replacing `1` with the trial task number. Choose `temporary` to finish without saving, or select `project`, `user` or `system` to preview a declaration. Scripts must specify a scope such as `--scope project`. Adding `--apply` asks to save **one new declaration**. A trusted Nix configuration can read it through `lib.environment`. Installation and activation are separate steps. Use `pikanix env verify 2` with the new declaration task number to check the original write receipt, declaration file and available executable separately.

Use `pikanix env history` to find trial and declaration numbers, or `pikanix env history jq` to see just jq. Open `pikanix env show 1` for trial details and the original directories. In each directory, `pikanix env reconcile --here` checks all recorded declarations. Use `pikanix env verify --here` to check executable paths as well. Neither command retries a write.

### Available operations

The [NixOS module](./nix/module.nix) defaults to off. An administrator selects eligible user IDs for each operation. With flakes enabled, `nix run .# -- capability list` lists the registry from this checkout even without the executor.

The [capability registry](./docs/reference/capabilities.md) holds the single authoritative list of all eleven operations, with each exact task scope, effect, limit and module option. The three checks in a default `plan check` are system generations, failed system services and disk space. Optional checks, the build probe, tool trials and the user-service restart are documented next to the guides that use them.

> [!WARNING]
> Restarting a service can interrupt work and change application data. It requires separate approval naming the unit each time. A standing allow rule cannot authorize it. The system services listed by diagnostics are outside this repair operation.

### Permissions

The per-user executor checks the caller, task, handoff, scope, deadline, baseline and policy. Programs sharing a UID share a trust boundary. The executor accepts no arbitrary shell commands or flake URLs.

- **Review** the exact resource with `pikanix policy explain TASK nixos.current-system --version 1` for a current-system task. Replace `TASK` with its ID. Managed calls ask by default. Deny takes precedence over ask, then allow.
- **Restrict** inspection tasks with `--read-only` on `task create` or `plan create`. Free-text constraints are for human review. Only registered read-only scopes pass this flag.
- **Approve** a task for its current handoff and baseline. Confirming a plan sets the order of work and grants no permissions.

## Plans and recovery

**Keep the original plan.** If a terminal closes mid-run, start with `pikanix task list` under the same account and state directory. Replace the placeholders below with the saved IDs and file path.

| Question | Command |
| --- | --- |
| Who owns the next step and what is its status? | `pikanix task show TASK` |
| Was the effect verified? | `pikanix action show TASK ACTION` |
| Which attempt produced a result? | `pikanix artifact show TASK ARTIFACT` |
| What remains in the plan? | `pikanix plan show FILE` |

If a receipt is missing, inspect the original job before retrying. Follow [reconciliation instructions](./docs/system/execution.md) for uncertain outcomes. Once reviewed, use `pikanix plan run FILE --confirm VALUE` with the exact value from the latest preview. A saved plan stops at a blocked step and skips verified steps on resume. Starting a workflow again creates fresh tasks.

<details>
<summary>Sessions, Pika Agent and reusable workflows</summary>

- **Sessions** · `pikanix session create` returns an ID. Add `--session ID --agent pika` to `task create` to associate a task with both. Closing a session leaves tasks intact. A handoff invalidates the old executor’s authority.
- **Planning** · `pika` is the only built-in planning identity. Tasks from `plan create` and `workflow start` are manual unless you add `--agent pika`. Use `plan export 1 2` to reconstruct a draft, or `pikanix agent plan 1 2` with actual read-only Pika task IDs and save the output to a new file. Review the order before running it. An optional [local GGUF model](./docs/guide/plans.md#可选的本地模型排序) can help with supported requests or ordering.
- **Workflows** · `pikanix workflow register check@1 nixos.current-system@1 nix.store-space@1` saves a sequence with pinned versions. Inspect it with `pikanix workflow show check@1`. Save the output of `pikanix workflow start check@1` to a new plan file.
- **External proposals** · `pikanix proposal catalog` lists the current system check. Add `--include-diagnostics` for [three more checks](./docs/guide/proposals.md#允许建议只读诊断). Use `proposal review --only` to select the versions you will review. Review reads no task state and neither starts nor isolates the external client.

</details>

<details>
<summary>Local data, upgrades and rollback</summary>

Tasks live in `$XDG_STATE_HOME/pikanix/tasks.json`. If the variable is unset or relative, the directory defaults to `~/.local/state/pikanix/`. Workflows use `workflows.json` there. Save plan files separately. Keep secrets out of arguments and evidence.

Task storage upgrades on demand, up to v12. Saving yq-go rules, approvals, managed trial records or declarations requires v10. Saving a failed service’s restart count or exit time requires v11. Saving a verified GC root count requires v12. Older clients reject unsupported versions. The [administrator journal](./docs/system/boot.md#日志与兼容) upgrades independently. Update the CLI, module and executor together for execution protocol v2. Before upgrading or rolling back, stop writes and preserve the entire state directory and plans. See the [version and compatibility guide](./docs/reference/compat.md#回退时要知道的事) to inspect backup copies without replaying work.

</details>

## Design

PikaNix keeps the goal, permissions and evidence for each task on your machine. You can return after a reboot or take over from Pika Agent and inspect the same records. The CLI works with inference off by default and downloads no models automatically.

PikaNix builds on NixOS modules, the Nix Store, derivations, flakes and generations. The [architecture draft](./docs/design/architecture.md) describes a shared path for direct commands and agent suggestions. The diagram shows the target design, including future desktop interfaces.

```mermaid
flowchart TD
    U["CLI · GUI · Agent UI"] --> D["Choose an operation"]
    U --> A["Ask an agent for a proposal"]
    A --> D
    D --> T["Review tasks and expected effects"]
    T --> G["Gateway and per-task authorization"]
    G --> E["Executor checks scope and baseline"]
    E --> N["NixOS · Nix · systemd"]
    N --> R["Record receipts and verification"]
    R -->|Resume| T
```

The **agent** plans, a **session** holds context and a **service** can trigger work. Each **task** owns a goal and its authorization. An **action** records attempts and outcomes. An **artifact** identifies a versioned result. Knowing an ID grants no access.

## Roadmap

**Target experience** · [A NixOS update across a reboot](./docs/design/architecture.md#一次跨重启的系统更新)

Preview changes → Build a candidate → Approve activation → Resume verification after reboot → Investigate failures and choose a recovery option.

| Stage | Available today | Limits |
| --- | --- | --- |
| P6–P7 · [Checks and resumption](./docs/guide/diagnostics.md) | Check the system, review history and resume unfinished steps | Repair requires separate approval to restart one preconfigured user service |
| P8 · [Shared operations](./docs/guide/plans.md) | Select operations directly or review a proposal and reuse a matching read-only check group | Natural language suggestions require an explicit local model and grant no permissions |
| P9 · [Change previews](./docs/system/changes.md#变更前预览和变更后对比) | Compare declarations, system closures and saved observations | Declaration changes cannot establish service health |
| P10 · [Controlled activation](./docs/system/activation.md) | Administrators can build a pinned candidate, try it live or change the boot default | Disabled by default. Persistent changes require a [supported UEFI layout](./docs/system/boot.md). Reboot is manual |
| P11 · [Verification and recovery](./docs/system/changes.md) | Check the system and services across reboots, approve rollback separately and verify again | Application data needs separate recovery |
| P12 · [Environments](./docs/guide/environments.md) | Try jq and ripgrep and save a project, user or system declaration | Trusted configuration must adopt the declaration. Installation and activation remain separate decisions |
| P13 · [Previous checks](./docs/guide/diagnostics.md#回看同一组检查) | Compare the latest check with the newest earlier check that has the same ordered steps, even when other checks ran in between | Saved observations only; missing results stay unknown |
| P14 · [Program origin](./docs/guide/environments.md#先看终端里的程序来自哪里) | Locate the first program on this terminal's PATH and its Store entry without running it | Does not prove who installed it or which configuration selected it |
| P15 · [Closure explanation](./docs/system/changes.md#解释为什么包含某个输出) | Trace one exact Store path or a located program through a closure export's shortest reference chain | Export references only; not installation, module responsibility or runtime proof |
| P16 · [YAML tool trial](./docs/guide/environments.md) | Try yq-go offline and save a project, user or system declaration | Separate authorization and explicit configuration adoption; saving uses task format v10 |

**P17 · Space study** · Candidate listing removed a dangling automatic GC root in an isolated guest. Diagnostics still report `reclaimable=unknown`. See the [reclaimable-space study](./docs/design/store-space-study.md).

Longer-term goals include desktop integration, managed third-party clients, service automation, user-owned memory and an ISO installer with optional AI components.

## Documentation

Start with the English [capability registry](./docs/reference/capabilities.en.md), [task states and next steps](./docs/reference/task-states.en.md) or [minimal checks](./docs/design/minimal-checks.en.md). The [documentation index](./docs/README.md) identifies the authoritative pages and organizes the Chinese guides by role.

- **What works today** · [Implementation status](./docs/status.md) · [Capability registry](./docs/reference/capabilities.md) · [Versions and compatibility](./docs/reference/compat.md)
- **Daily use** · [Diagnostics](./docs/guide/diagnostics.md) · [Plans and workflows](./docs/guide/plans.md) · [Tool trials](./docs/guide/environments.md)
- **System changes** · [Preview and verify](./docs/system/changes.md) · [Runtime activation](./docs/system/activation.md) · [Boot and recovery](./docs/system/boot.md)
- **Design and maintenance** · [Architecture](./docs/design/architecture.md) · [Anti-patterns](./docs/design/anti-patterns.md) · [Task history and migration](./docs/guide/tasks.md#升级备份和回退)

## Contributing

PikaNix is an independent early-stage project. Start with the [contributor guidelines](./AGENTS.md). Focus changes on one observable behavior and include the relevant checks.

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
```

Run `nix flake check` for the [seven checks](./nix/checks.nix) covering the package, CLI, module, build probe, configuration previews, tool declarations and documentation. This command does not boot a VM.

To check the docs separately, run `cargo build --locked` and then `python3 tools/check_docs.py ./target/debug/pikanix`. The check verifies local links, [regression test names](./docs/design/regressions.md) and the [capability registry](./docs/reference/capabilities.md). It runs the quick start and read-only plan commands in a temporary directory. It compares other documented commands and options against CLI help without running administrator actions.

See the [architecture decisions](./docs/README.md#架构决策记录) for design trade-offs and the [first review](./docs/design/review-01.md) for examples of how the checks evolved.

Run the relevant guest tests separately on a builder with `kvm` and `nixos-test`. Add `--rebuild` to rerun a cached test.

| What to verify | Command |
| --- | --- |
| [User isolation, permissions and resumption after reboot](./nix/vm-test.nix) | `nix build .#vm-test --no-link -L` |
| [Temporary activation, rollback and interrupted checks](./nix/activation-test.nix) | `nix build .#activation-test --no-link -L` |
| [Initial system closure, UEFI boots and recovery](./nix/boot-test.nix) | `nix build .#boot-test --no-link -L` |
| [Tool trials, declarations and recovery](./nix/environment-test.nix) | `nix build .#environment-test --no-link -L` |

## License

Choose either the [MIT License](./LICENSE-MIT) or the [Apache License 2.0](./LICENSE-APACHE).

<p align="center">
  <a href="./README.zh-CN.md">简体中文</a> · <a href="#try-the-cli">Back to quick start</a>
</p>
