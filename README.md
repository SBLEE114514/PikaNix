<p align="center">
  <img src="./docs/pikanix.svg" width="100%" alt="PikaNix — Built to evolve. Designed to recover.">
</p>

<p align="center">
  <strong>An agent-native system for NixOS</strong><br>
  Keep control of what agents can change, verify what happened, and resume work across restarts.
</p>

<p align="center">
  <a href="#try-the-cli">Try the CLI</a> ·
  <a href="#nixos-prototype">NixOS prototype</a> ·
  <a href="#example">Example</a> ·
  <a href="#design">Design</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="./Agent-native-NixOS-v0.7.md">Architecture v0.7</a> ·
  <a href="#中文简介">中文简介</a>
</p>

> [!NOTE]
> **Development preview.** The CLI records work across restarts. An opt-in NixOS module adds two managed operations for ordinary users. The [NixOS VM test](./nix/vm-test.nix) verifies per-user permissions and recovery across a reboot.

## Try the CLI

With Rust 1.89 or newer and Cargo, run this example from the project root. It uses a temporary state directory and sample evidence. PikaNix records the build steps without launching the example build or opening the report.

```sh
cargo build --locked
(
  set -e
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

Use `task list`, `action show TASK ACTION` and `artifact show TASK ARTIFACT` to inspect progress. For manual actions, only verified non-execution permits a retry. Task and artifact IDs confer no permissions. Keep secrets out of command arguments and evidence.

State lives in `$XDG_STATE_HOME/pikanix/tasks.json` or `~/.local/state/pikanix/tasks.json` when the variable is unset or relative. Managed operations use v3 or newer. Creating a session or assigning an agent requires at least v4. Saving a user rule or task approval upgrades the store to v5. A byte-for-byte backup preserves the previous version. See the [CLI and recovery guide (中文)](./docs/task-progress.md) for upgrade and rollback instructions.

Run `cargo test --workspace --locked` to exercise the CLI in temporary directories.

## Agents and sessions

Pika Agent (`pika`) is the only built-in planning identity. Run `pikanix agent list` or `pikanix agent show pika` without a model or service. This preview uses the local registry to propose steps for tasks you assign to Pika. Inference is off by default. PikaNix does not download models or start a background agent.

Use `pikanix session create` to get a session ID and add `--session ID --agent pika` to `task create`. Both flags are optional. Closing a session keeps its tasks accessible. A handoff changes the planner and fences the old executor without issuing new permissions. See the [session walkthrough (中文)](./docs/task-progress.md).

To start from a request, try `printf '%s\n' 'check current system, run build probe' | pikanix agent ask`. The default parser accepts a small set of complete phrases. Review the effects, then use `pikanix plan create nixos.current-system@1 nix.build-probe@1` to create both tasks and print a JSON proposal. Save it to a new file.

For two existing Pika tasks, save a proposal with `pikanix agent plan 1 2 > plan.json`. Reorder or remove steps, then run `pikanix plan show plan.json`. The CLI checks the entire draft against local tasks and shows what to inspect next. To proceed, use `pikanix plan run plan.json --confirm 1@0,2@0` with the actual ordered task IDs and handoff numbers from the preview. Execution checks authorization at each step, stops when blocked and skips verified operations on resume. See the [local plan walkthrough (中文)](./docs/local-plans.md).

On a configured NixOS host, add `--local-model /path/to/model.gguf` to `agent ask` to suggest operations or to `agent plan` to reorder existing tasks. Supply one instruction on standard input. PikaNix validates its answer before producing a draft. See [requirements and isolation (中文)](./docs/local-plans.md#可选的本地模型排序).

External clients can suggest operations using the static JSON from `pikanix proposal catalog`. Review a saved suggestion with `pikanix proposal review --only nixos.current-system@1 < suggestion.json`. This limits the review to inspecting the running system. The review reads no task state and grants no authority. See the [proposal format and client example (中文)](./docs/external-proposals.md).

## Reusable workflows

Save a sequence with `pikanix workflow register check@1 nixos.current-system@1 nix.build-probe@1`. Inspect it with `pikanix workflow show check@1`. Each `pikanix workflow start check@1` creates fresh tasks and prints a plan for review. Save the plan to a new file. To resume, use the original plan. Each step keeps its exact capability version and resource, and authorization is checked per task. See the [workflow walkthrough (中文)](./docs/workflows.md).

## NixOS prototype

From this checkout on `x86_64-linux` with flakes enabled, run `nix run .# -- capability list` to inspect the registry. Discovery works without the executor. Run `nix flake check` for the package, CLI, module and fixed probe checks. These commands leave the running system configuration unchanged.

| Capability | Exact task scope | What the executor checks |
| --- | --- | --- |
| `nixos.current-system` v1 | `nixos:current-system` | The store path of the running NixOS generation. |
| `nix.build-probe` v1 | `nix:probe` | A fixed local derivation, its registered output, deriver and exact contents. |

The [NixOS module](./nix/module.nix) is disabled by default. An administrator selects local user IDs separately for each operation. The per-user executor checks the task, caller, scope, handoff, deadline and installed policy before dispatch and commit. It accepts no caller-supplied commands, projects or flake URLs. Processes sharing a UID are in the same trust domain.

Managed calls ask by default. Run `pikanix policy explain TASK nixos.current-system --version 1` to see the requested scope, matching rules and approval needed. A local owner can approve that task for its current handoff and baseline, or set a standing rule for an exact capability and optionally a planner. Deny takes precedence over ask, then allow. Update the CLI and executor together for protocol v2.

When a receipt is missing, inspect the original operation and follow `task show`. The executor can recheck existing state after a handoff without resubmitting a build. See the [managed execution guide (中文)](./docs/managed-execution.md) for examples. On a builder with the `kvm` and `nixos-test` features, run `nix build .#vm-test --no-link -L` separately from `nix flake check`.

## Example

Imagine asking an agent to build a project under two constraints.

> Install a compiler for this project, build the project, and keep my system configuration unchanged. Do not send my source code to a remote service.

This example describes a future project build. The current build probe uses only a fixed test recipe.

1. The agent creates a task with the requested outcome and constraints.
2. A trusted capability prepares a temporary Nix environment with the requested toolchain.
3. The build runs with scoped filesystem access and no unauthorized network access.
4. The system records the action, verifies the result, and stores a reference to the generated artifacts.
5. If the agent exits or the user changes agents, another authorized agent can inspect the recorded result and continue without blindly repeating the build.

For a permanent change, PikaNix would build a candidate NixOS generation, show the proposed changes, and check authorization before activation. Afterward it would verify the running system and the next boot target separately. Rolling back a generation would still leave application data to recover independently.

## Design

PikaNix builds on NixOS modules, reproducible builds, and system generations. A task should survive the session that started it. Users should be able to inspect it from the CLI, switch agents, or turn off AI services and keep using their desktop and recovery tools.

### Core principles

| Principle | Design intent |
| --- | --- |
| **Progressive disclosure** | Show goals, consequences, necessary decisions and results first. Keep plans, permissions, evidence and recovery details available on demand. |
| **Simplicity** | Reuse NixOS mechanisms and add interfaces where a real replacement or test needs them. |
| **Evolvability** | Replace components, evolve interfaces, and migrate persisted state without discarding users' work. |
| **NixOS-native** | Use NixOS concepts directly, including modules, store paths, derivations, flakes, and generations. |
| **Deterministic capabilities** | Prefer structured and verifiable operations. Allow reusable user-owned workflows and a constrained shell. |
| **Task-level authority** | Grant scoped, revocable authority for individual tasks. Keep privileged credentials outside the agent. |
| **Model and agent independence** | Support interchangeable agents and optional local or remote inference. Ordinary system operation remains available without AI. |
| **User sovereignty** | Keep capabilities and long-term memory under user control. Treat GUI, CLI, and agent interaction as equal entry points. |
| **Privacy and recovery** | Separate read access from data disclosure. Record effects and use resource-specific recovery mechanisms. |

### Architecture at a glance

```mermaid
flowchart TD
    U[User] --> UI[GUI / CLI / Agent UI]
    UI --> H[Deterministic high-level operations]
    UI --> A[Optional intent interpretation]
    A -->|Proposal| H
    H --> W[Versioned workflows]
    W --> G[Agent Gateway]
    H --> G
    UI -->|Low-level CLI| G
    UI --> OS[Native NixOS interfaces]
    A --> I[Local inference or approved remote API]
    G --> T[Tasks / actions / artifacts]
    G --> R[Capability registry / memory]
    T --> P[Task authorization]
    P --> C[Rust capability execution]
    C --> OS
    OS --> N[NixOS modules / Nix / systemd / Linux]
```

In the proposed architecture, users can choose an operation directly with AI off. An agent can also suggest one and clarify scope. Both paths share the same tasks, checks and recovery records. Privileged execution and data egress are independently enforced for managed agents and their subprocesses. Users retain access to native NixOS interfaces.

Six concepts have separate lifecycles.

- **Agent** — a replaceable decision maker.
- **Session** — continuous interaction context.
- **Service** — ongoing operation or event trigger.
- **Task** — a goal with a scope, authority, and completion criteria.
- **Action** — an identified operation with a recorded outcome.
- **Artifact** — a versioned result with independent access controls.

For example, a long-running service can create a bounded task each night. Changing the default agent does not silently transfer existing tasks or their permissions.

## Roadmap

The first milestone is one end-to-end workflow on NixOS, with failure cases tested in an isolated environment.

- [x] Project principles, architecture draft, and development guidelines.
- [x] Rust task model, local persistence, and a CLI to create and inspect tasks.
- [x] Local action history, owner-reported receipts and checks, artifact metadata, task acceptance and cancellation.
- [x] Versioned registry, running-system inspection and a fixed Nix build probe.
- [x] Per-user executor, task authorization, revocation and read-only reconciliation.
- [x] NixOS module and flake packaging for x86_64-linux.
- [x] Boot the NixOS VM and verify user services, cross-user isolation and reboot recovery.
- [x] Pika Agent identity, local sessions and explicit task handoff.
- [x] User rules and task-scoped approvals.
- [x] Editable local proposals with task handoff and recovery guidance.
- [x] Opt-in local GGUF inference for ordering an existing selection of tasks.
- [x] Bounded natural-language requests, explicit task creation and resumable plan execution.
- [x] Public capability catalog and read-only review of external JSON proposals.
- [x] User workflows with pinned dependencies and revision comparison.

The next stages are provisional. P6 also improves how the existing CLI presents effects and results.

- [ ] **P6** — Expand [practical NixOS capabilities](./docs/p5-review.md). Start with read-only checks for generation and boot targets, failed services, and disk and Nix Store usage. Separately authorize a narrowly scoped service restart.
- [ ] **P7** — Provide deterministic high-level operations that work without AI. Keep the low-level CLI for scripts, inspection and recovery.
- [ ] **P8** — Interpret intent, clarify ambiguous scope and let users revise suggestions before execution.
- [ ] Managed third-party clients.
- [ ] Optional AI components in a future ISO installer, backed by NixOS declarations.

Later work can extend user-owned memory, service automation, and desktop integration. The roadmap may change as the prototype validates the design.

## Documentation

- [Task progress and recovery](./docs/task-progress.md) — CLI walkthrough, retry rules and storage migration (Chinese).
- [Managed execution](./docs/managed-execution.md) — NixOS policy, local capabilities, handoff, recovery and VM checks (Chinese).
- [Architecture v0.7](./Agent-native-NixOS-v0.7.md) — the complete design and proposed acceptance tests (Chinese).
- [AGENTS.md](./AGENTS.md) — engineering constraints and verification guidelines for Codex and contributors (Chinese).

## Contributing

PikaNix is an independent, early-stage project. Architecture feedback, NixOS integration ideas, and small, testable contributions are welcome. Start with the design documents and keep proposals focused on concrete use cases.

## License

You may use PikaNix under either the [MIT License](./LICENSE-MIT) or the [Apache License, Version 2.0](./LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

## 中文简介

PikaNix 是一个仅面向 NixOS 的 Agent 原生系统项目，致力于让 AI 通过确定、可组合、可验证的系统能力完成工作，并将授权、执行记录、用户记忆和恢复机制独立于具体 Agent 管理。设计目标是让用户自由切换 Agent，选择本地模型或远程 API，也可以继续通过传统 GUI 和 CLI 操作系统。

例如，用户要求在临时环境中编译项目，并禁止外传源码。即使中途关闭会话，下一位获授权的执行者也应先检查原构建和回执，避免重复启动作业。

初次试用可运行 `pikanix capability list`，再用 `pikanix agent ask` 输入「检查当前系统」预览建议。**补充更多实用的基础能力**已列入路线图。优先候选包括系统代际与启动目标核对、失败服务诊断、磁盘与 Nix Store 占用检查。参见 [P5 使用体验与架构审核](./docs/p5-review.md)。

暂定顺序为 P6 扩充基础能力并改善已有交互，P7 提供关闭 AI 后也能使用的高级操作，P8 完善意图理解与范围澄清。采用[渐进式披露](./Agent-native-NixOS-v0.7.md#高级操作与意图)，先展示目标、影响、必要决策和结果，用户可随时展开证据或接手。未来的 `pikanix diagnose`、`pikanix install firefox` 和 `pikanix rollback` 仅为命令设计示例，当前 CLI 尚未提供。

Rust CLI 已支持记录操作意图、每次尝试的回执和核验结果、产物来源，以及任务验收与取消。重新打开终端后，可以按原编号核对进度。参见[运行示例](#try-the-cli)和[任务进度与恢复指南](./docs/task-progress.md)。

系统只内置 Pika Agent（`pika`）。当前支持任务归属、会话、显式移交和[可编辑的本地计划](./docs/local-plans.md)。用 `pikanix agent ask` 输入「先检查当前系统，再核验构建探针」。核对建议后可创建任务、编辑计划并按顺序执行。每步单独核验授权，中断后可跳过已核验的操作。默认关闭推理，可用 `--local-model` 为单次建议或排序指定本地 GGUF 模型。关闭会话不会取消任务。

常用步骤可以注册为[个人工作流](./docs/workflows.md)。每版固定能力版本、资源和顺序。升级时可查看增删和顺序变化，缺少依赖的版本会停用。每次启动创建新的任务和计划，接续已有工作时使用原计划。

第三方工具可通过[离线提案协议](./docs/external-proposals.md)建议操作。审阅时可以限定能力和版本，无需披露任务或授权记录。当前只交换数据，不会启动或隔离外部客户端。

受管操作默认询问。用 `pikanix policy explain 1 nixos.current-system --version 1` 查看任务 1 的申请范围、匹配规则与批准状态。用户可按任务批准，或按能力和规划归属设置长期规则。禁止优先于询问，询问优先于自动允许。请同时升级 CLI 与执行器。

手工记录仍可独立使用。启用 NixOS 模块并配置用户权限后，本地执行器可核对当前系统路径、构建和核验固定探针。执行器不接收任意项目或命令。已在 x86_64-linux 的 NixOS 虚拟机中验证用户服务、跨用户隔离、构建期间撤销授权和重启恢复。参见[受管执行与恢复](./docs/managed-execution.md)。

项目采用双许可证，可任选 [MIT](./LICENSE-MIT) 或 [Apache-2.0](./LICENSE-APACHE)。

未来的 ISO 安装向导允许跳过 AI 配置，按需选择第三方客户端、本地推理服务和小模型。安装后仍可调整。安装组件不会自动授权。

[阅读中文架构草案](./Agent-native-NixOS-v0.7.md) · [开发与验证指引](./AGENTS.md) · [查看路线图](#roadmap)
