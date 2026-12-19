<p align="center">
  <img src="./docs/pikanix.svg" width="100%" alt="PikaNix — Built to evolve. Designed to recover.">
</p>

<p align="center">
  <strong>An agent-native system for NixOS</strong><br>
  Keep control of what agents can change, verify what happened, and resume work across restarts.
</p>

<p align="center">
  <a href="#try-the-cli">Try the CLI</a> ·
  <a href="#example">Example</a> ·
  <a href="#design">Design</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="./Agent-native-NixOS-v0.4.md">Architecture v0.4</a> ·
  <a href="#中文简介">中文简介</a>
</p>

> [!NOTE]
> **Local CLI prototype.** Track tasks, attempts, receipts, verification and artifact references across restarts. The records come from the local user. Managed execution, policy enforcement and NixOS packaging are planned.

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

Use `task list`, `action show TASK ACTION` and `artifact show TASK ARTIFACT` to inspect progress. If a receipt is missing, check the original job. Only verified non-execution permits a retry. Task and artifact IDs confer no permissions. Keep secrets out of command arguments and evidence.

State lives in `$XDG_STATE_HOME/pikanix/tasks.json` or `~/.local/state/pikanix/tasks.json` when the variable is unset or relative. **Upgrading from P0** automatically saves `tasks.v1.json.bak` before the first successful write to a v1 store. See the [CLI and recovery guide (中文)](./docs/task-progress.md) for failure cases and rollback.

Run `cargo test --workspace --locked` to exercise the CLI in temporary directories.

## Example

Imagine asking an agent to build a project under two constraints.

> Install a compiler for this project, build the project, and keep my system configuration unchanged. Do not send my source code to a remote service.

Here’s how PikaNix would handle that request.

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
    UI --> A[Replaceable agents]
    UI --> G[Agent Gateway]
    UI --> OS[Native NixOS interfaces]
    A --> I[Local inference or approved remote API]
    A --> G
    G --> T[Tasks / actions / artifacts]
    G --> R[Capability registry / memory]
    T --> P[Task authorization]
    P --> C[Rust capability execution]
    C --> OS
    OS --> N[NixOS modules / Nix / systemd / Linux]
```

In the proposed architecture, the gateway provides a shared integration point. Privileged execution and data egress are independently enforced for managed agents and their subprocesses. Users retain access to native NixOS interfaces.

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
- [ ] Capability registry and one constrained, verifiable NixOS workflow.
- [ ] Managed execution, task authorization, and recovery checks.
- [ ] Replaceable agent and inference integration.
- [ ] NixOS module and flake packaging, with a reproducible VM demonstration.

Later work can extend the set of capabilities, user-owned memory, service automation, and desktop integration. The roadmap may change as the prototype validates the design.

## Documentation

- [Task progress and recovery](./docs/task-progress.md) — CLI walkthrough, retry rules and storage migration (Chinese).
- [Architecture v0.4](./Agent-native-NixOS-v0.4.md) — the complete design and proposed acceptance tests (Chinese).
- [AGENTS.md](./AGENTS.md) — engineering constraints and verification guidelines for Codex and contributors (Chinese).

## Contributing

PikaNix is an independent, early-stage project. Architecture feedback, NixOS integration ideas, and small, testable contributions are welcome. Start with the design documents and keep proposals focused on concrete use cases.

## License

You may use PikaNix under either the [MIT License](./LICENSE-MIT) or the [Apache License, Version 2.0](./LICENSE-APACHE), at your option (`MIT OR Apache-2.0`).

## 中文简介

PikaNix 是一个仅面向 NixOS 的 Agent 原生系统项目，致力于让 AI 通过确定、可组合、可验证的系统能力完成工作，并将授权、执行记录、用户记忆和恢复机制独立于具体 Agent 管理。设计目标是让用户自由切换 Agent，选择本地模型或远程 API，也可以继续通过传统 GUI 和 CLI 操作系统。

例如，用户要求在临时环境中编译项目，并禁止外传源码。即使中途关闭会话，下一位获授权的执行者也应先检查原构建和回执，避免重复启动作业。

Rust CLI 已支持记录操作意图、每次尝试的回执和核验结果、产物来源，以及任务验收与取消。重新打开终端后，可以按原编号核对进度。参见[运行示例](#try-the-cli)和[任务进度与恢复指南](./docs/task-progress.md)。

当前版本由本地用户填写回执和核验依据，不授予权限、不执行任务，也不读取产物内容。NixOS Module 和 Flake 仍在规划中。

项目采用双许可证，可任选 [MIT](./LICENSE-MIT) 或 [Apache-2.0](./LICENSE-APACHE)。

[阅读中文架构草案](./Agent-native-NixOS-v0.4.md) · [开发与验证指引](./AGENTS.md) · [查看路线图](#roadmap)
