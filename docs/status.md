# 实现状态

[文档索引](./README.md) · [架构草案](./design/architecture.md) · [能力登记表](./reference/capabilities.md) · [版本与兼容](./reference/compat.md)

**本页是"现在到底实现了什么"的唯一权威。** [架构草案](./design/architecture.md)描述目标和原则，[路线图](../README.zh-CN.md#路线图)描述阶段划分，两者都不回答某一功能是否已经能用。凡本页与草案冲突，以本页为准；草案中未在本页列出的机制按设计目标阅读。

本文描述当前开发工作区。包版本仍为 `0.1.0-dev.28`（`Cargo.toml`）。GitHub 快照 `b051fc3` 也使用该版本号，其能力与存储格式见该快照自己的状态页。

## 用户可直接使用的部分

| 范围 | 状态 | 入口 |
| --- | --- | --- |
| 任务、操作、产物的手工记录与恢复 | 已实现。CLI 只校验记录之间的一致性，不能证明外部作业确实运行过。 | [任务进度与恢复](./guide/tasks.md) |
| 本地状态与下一步 | `status` 首三行统计最近检查组中有问题、无问题和含未知结果的步骤。`status --next` 只打印一条命令，与所选任务的 `task show` 一致。首次查看给出只读预览命令。 | [系统检查](./guide/diagnostics.md) |
| 会话、规划归属与显式移交 | 已实现。`pika` 是唯一内置规划身份，移交不启动推理、不签发授权。 | [会话与任务移交](./guide/tasks.md#会话与任务移交) |
| 用户长期规则与单次任务批准 | 已实现。`deny` > `ask` > `allow`，无匹配时询问，无法解释的规则拒绝执行。 | [长期规则与任务批准](./system/execution.md#长期规则与任务批准) |
| 十一项受管能力 | 已登记。用户服务重启、关键服务检查、系统程序来源查询和工具试用默认关闭，需管理员在模块中按 UID 开放。 | [能力登记表](./reference/capabilities.md) |
| 默认三项系统检查与检查组历史 | 已实现。`plan check`、`plan history`、`plan report`、`plan resume`、`plan diff`，含离线 `--json` 摘要。失败服务的本机详情显示结果、重启次数和主进程最近退出时间，缺失值为 `unknown`。 | [用 PikaNix 检查系统](./guide/diagnostics.md) |
| 持久 GC 根计数 | `nix.store-space@1` 在本机详情中按 Store 目标去重统计 `/nix/var/nix/gcroots` 下的根。缺记录或无法完整核实时显示 `gc_roots=unknown`。 | [空间检查](./guide/diagnostics.md) |
| 单项检查与同范围历史对比 | 本地已实现。用 `plan check --pick` 选择一项并接续匹配的未完成单项组，用 `plan diff --previous [GROUP]` 离线选择最近的同范围普通组。 | [系统检查](./guide/diagnostics.md) |
| 程序位置与闭包引用链 | 本地已实现。`env which` 查看当前 PATH 的首个可执行文件，`plan why` 解释已有闭包导出中的一条最短引用链。 | [程序位置](./guide/environments.md#先看终端里的程序来自哪里) · [闭包引用链](./system/changes.md#解释为什么包含某个输出) |
| 系统程序来源 | 手工任务可用 `nixos.program-origin@1` 核对指定程序的 Store 输出，以及同一系统的包声明是否直接列出该输出。逐任务批准，未发布清单时保留 `listed=unknown`。 | [核对系统程序来源](./guide/diagnostics.md#核对系统程序来源) |
| PikaAgent 终端工作台 | `pikanix tui --once --plain` 离线显示检查组、逐项进度和任务状态。首次查看不创建状态目录。`--once` 或 `--plain` 单独使用也只输出一帧，80 列可读，无颜色和图形边框。`tui --operations` 列出能力，`tui --preview 能力名@版本` 只预览目标、范围、效果与许可。`tui --review [任务号]` 只读审阅。看板和任务详情沿用 `plan report` 的逐项恢复命令。交互式 `pikanix tui` 可查看变更、逐项批准与接续检查、审阅并执行独立的手工计划任务或确认暂停。 | [快速演示](./guide/quick-demo.md#reopen-the-work) |
| 本地计划与工作流 | 已实现。计划文件、`workflow register/show/start/check`，工作流格式 1。启动需手动执行命令，没有定时触发。 | [本地计划与工作流](./guide/plans.md) |
| 第三方 JSON 提案审阅 | 已实现。可供人阅读，也可用 `proposal review --json` 读取接受或拒绝结论。审阅不授权，仍限手工交换数据。 | [审阅第三方 Agent 的建议](./guide/proposals.md) · [脚本输出](./guide/proposals.md#用脚本读取审阅结论) |
| 可选本地模型建议 | 已实现，须显式指定本地 GGUF。只预览建议或调整只读步骤顺序，不创建任务、不授予权限。 | [可选的本地模型排序](./guide/plans.md#可选的本地模型排序) |
| 变更前预览与变更后对比 | 已实现三种离线路径：`lib.preview` 声明导出、`nix path-info` 闭包清单、本机系统产物中的已发布声明（默认关闭）。 | [预览与跟踪 NixOS 变更](./system/changes.md) |
| 跨重启跟踪与核验 | 已实现。`plan track`、`plan verify`（含 `--live`、`--recovery`）、`plan report --change` 与 `saved_change` JSON。 | [变更后](./system/changes.md#变更后) |
| 工具试用与范围声明 | 本地已实现 jq、ripgrep 和 yq-go。yq-go 另设试用名单，可信配置需要显式设置 `includeYqGo = true` 才读取其声明。相关受管记录需要任务格式 v10。 | [工具试用与声明](./guide/environments.md) |

## 管理员可直接使用的部分

| 范围 | 状态 | 入口 |
| --- | --- | --- |
| 模块与按 UID 的权限上限 | 已实现。模块默认关闭，名单默认留空。 | [模块配置](./system/execution.md#模块配置) |
| 固定候选构建、临时激活与运行时回退 | 已实现，默认关闭（`activationOwners`）。仅 root 进程可用，写独立主机日志。 | [临时激活](./system/activation.md) |
| 默认启动项变更与恢复 | 已实现，默认关闭（`bootOwners`）。限支持系统代际的 NixOS + UEFI + systemd-boot，不自动重启。 | [选择下次启动的系统](./system/boot.md) |
| 主机日志与回退审批 | 已实现，格式 v2，上限 1024 条，无自动清理。 | [日志与兼容](./system/boot.md#日志与兼容) |

## 尚未实现

以下条目在草案中作为设计目标出现，当前没有可用入口。文档不会为它们提供可执行命令；遇到时按设计目标阅读，不要按步骤执行。

- 图形界面、通用对话服务和桌面集成。CLI 是唯一入口。
- 受管第三方客户端接入：Agent Gateway、ASAPI、MCP 连接与隔离执行。当前只有手工交换的 JSON 提案审阅。
- 用户掌控的长期记忆（Memory Store）和跨任务记忆共享规则。
- 服务与定时触发自动化：没有调度器，工作流必须手动启动。
- ISO 安装向导与 AI 组件选择页；安装镜像仍是规划项。
- 自动恢复、应用数据迁移与配置源回滚。当前只核验并提示，恢复由用户或管理员另行操作。
- 跨主机调度、多机队列、插件 ABI 与微服务拆分。首版明确只做单机模块化单体。
- 安装者、配置来源与实际构建输入的证明。
- 可回收空间估算与垃圾回收。GC 根计数不改变 `reclaimable=unknown`。
- jq、ripgrep 和 yq-go 之外的试用工具。
- 远程推理。默认不下载模型、不启用远程后端。

## 验证入口

| 范围 | 依据 |
| --- | --- |
| Rust 检查与测试 | `cargo fmt --all -- --check`、`cargo check --workspace --locked`、`cargo test --workspace --locked` |
| 文档与 CLI 示例 | `cargo build --locked` 后运行 `python3 tools/check_docs.py ./target/debug/pikanix` |
| 模块、CLI、探针、配置预览、工具声明 | `nix flake check`（不启动虚拟机） |
| 用户隔离、权限、检查接续、重启 | `nix build .#vm-test --no-link -L` |
| 临时激活、运行时回退、中断的检查 | `nix build .#activation-test --no-link -L` |
| UEFI 启动项、EFI 镜像核对、恢复 | `nix build .#boot-test --no-link -L` |
| 试用、声明写入与接续 | `nix build .#environment-test --no-link -L` |

本地复验结果见[进度记录](../PROGRESS.md#本轮验证)。P17 的候选列举暂缓，实验现象和未验证项见[空间研究](./design/store-space-study.md)。

来宾测试需要 `kvm` 和 `nixos-test`，且执行构建的进程能访问 `/dev/kvm`。没有这些条件时不要声称相关场景已验证；只说明执行了哪些检查。

## 维护规则

1. 改变某功能的可用范围时，同一提交内更新本页。新增"已实现"行要有可运行的入口和验证方式。
2. 不要在本页记版本沿革。引入版本、格式版本和回退限制写进[版本与兼容](./reference/compat.md)。
3. 不要在架构草案里写"当前实现"。草案只写目标、约束和取舍，状态一律链到本页。
4. 本页与代码不一致时以代码为准，并修正本页。
