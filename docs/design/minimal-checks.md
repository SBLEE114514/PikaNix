# 最小验证清单

[文档索引](../README.md) · [实现状态](../status.md) · [任务状态表](../reference/task-states.md)

改完一处代码或读完一段逻辑想确认「我没想错」时，按这张表走。在本机运行需要 Rust 和 Cargo。依赖已缓存时可离线运行，无需管理员权限或 Nix。

## 五分钟路径

```sh
cargo build --locked
p=./target/debug/pikanix
"$p" plan check --preview      # 只看范围与许可，不建目录、不建任务
"$p" status                    # 读进度与执行器状态，首次运行不创建状态目录
```

预览显示 `NixOS: unknown` 时，先检查本账号的模块配置和系统许可。没有配置模块也可以查看检查范围。

## 每项看哪个字段

| 跑什么 | 看什么 | 什么叫通过 | 什么叫 blocked / 未知 |
| --- | --- | --- | --- |
| `plan check --preview` | 三个检查的名称、范围、效果、`NixOS` 和 `Manual` | 三项都能列出范围与许可 | 显示 `unknown` 表示无法核实权限，尚未运行检查 |
| `status` | 最近一组检查的进度、执行器套接字 | 空白账号显示 `No saved checks`，有历史时可回看上次结果 | `blocked` 表示需要人工核对 |
| `plan report --last --json` | `progress.{verified,pending,blocked,closed_without_verification}` | 退出码为 0 且能解析 | 没有记录时返回非零且不输出报告 |
| `task show N` | `Status`、`Handoff`、`Attempt` 行 | `Status` 与[状态表](../reference/task-states.md)对得上 | `NeedsReview` 表示结果未知，禁止重放 |
| `action show N 操作名` | `Receipt:`、`Verification:`、`Source` | 核验行引用同一次尝试的回执 | `Receipt: Unknown` 且 `Verification: none` 表示待核实 |

## 一段可复制的状态机回路

用临时状态目录，不碰你真实数据。预期看到 `InProgress → NeedsReview → ReadyForAcceptance → Completed`。

```sh
(
  set -eu
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  id=$("$p" task create --goal 验证状态机 --scope ./ --constraint 仅本机 --acceptance 走完四态)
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

想确认"拦得住"，把 `action verify` 那一行挪到 `action receipt` 之前，应当失败（`missing receipt`）。

## 按改动范围选测试

| 改了什么 | 先跑 |
| --- | --- |
| 状态机 / 回执 / 核验 | `cargo test --test progress_cli` |
| 授权、交接、撤销 | `cargo test --test authority_cli` |
| 计划、预览、工作流 | `cargo test --test plan_cli` |
| 执行器与策略决策 | `cargo test --test executor_cli --test policy_cli` |
| 模块选项与断言 | `nix flake check`（不启动虚拟机） |
| 准备发版 | 再加 4 个 VM 测试，见[实现状态](../status.md#验证入口) |

## 三条容易搞错的判断

1. **`blocked` 不是错误**，是系统拒绝替你决定。见[状态表的 blocked 一节](../reference/task-states.md)。
2. **`Verified` 不等于验收**，验收还要 `task complete` 并对照验收条件。
3. **`Recorded` 不代表刚执行过**：它表示同一逻辑操作已有核验记录，返回的是历史结果。
