# 任务状态表

[文档索引](../README.md) · [ADR 0001](../adr/0001-receipt-vs-verification.md) · [ADR 0002](../adr/0002-recheck-at-commit.md)

一页说明「看到这个状态，下一步找谁、看哪个字段」。状态由代码推出，不由记录里的自由文本推出——所以不要用界面文案反推结论。

## 任务状态（`Status`，`src/domain/task.rs:40-58` 与 `:137-158`）

| 状态 | 什么情况会出现 | 下一步该做什么 | 看哪个命令 |
| --- | --- | --- | --- |
| `Created` | 任务已创建，还没有任何操作记录 | 写第一条操作意图，或确认这份委托是否还值得做 | `task show` |
| `InProgress` | 最后一条操作只有意图，没有回执（手工操作） | 查原作业再补回执；不要重新开始 | `action show` |
| `NeedsReview` | ① 有回执但没有核验；② **受管**调用已派发但回执缺失 | ① 用 `action verify` 记录结果；② 先看原作业，执行器已消失时先 `task handoff` 再 `capability reconcile` | `task show`（会直接给出提示） |
| `Retryable` | 核验结论是"未执行"（`not-run`） | 只有这时才允许 `action retry`，并沿用原操作编号 | `action show` |
| `Failed` | 核验结论是失败 | 先核对已发生的影响，失败常伴随部分生效 | `action show` |
| `ReadyForAcceptance` | 最后一条操作已核验成功 | 对照验收条件写 `task complete --through 操作名 --evidence 备注` | `task show` |
| `Paused` | 被 `task revoke` 暂停，交接序号已增加 | 用 `task resume TASK --after 当前序号` 恢复；旧授权不会回来 | `task show` |
| `Completed` / `Cancelled` | 已封存，只读 | 只能查询历史；取消不恢复外部效果 | `task show`、`action show` |

`Paused` 由 `paused` 标记决定，优先于任何操作状态；`Completed`/`Cancelled` 由 `closure` 决定，优先于两者。

## 操作状态（`Step`，`src/domain/action.rs:38-60`）

| Step | 推出条件 | 含义 |
| --- | --- | --- |
| `AwaitingReceipt` | 没有回执 | 作业应当已开始，但没有观察到结果 |
| `NeedsReview` | 有回执、无核验 | 有人声称了结果，还没有人核对 |
| `Verified` | 核验成功 | 结果可信，但仍不等于验收 |
| `Failed` | 核验失败 | 已发生的影响需要单独处理 |
| `NotRun` | 核验确认未执行 | 唯一允许重试的入口 |

核验必须先有回执（`src/domain/action.rs:64-75`），所以「无回执 + 成功核验」这种组合在数据结构上不可能存在。

## 检查组里的 blocked（`Progress`，`src/cli/plan/history.rs:20-47`）

`plan report --json` 的 `progress` 只有四个值，判断顺序是固定的：

| 值 | 条件 | 含义 |
| --- | --- | --- |
| `verified` | 该组的受管操作已核验 | 有证据，可复算 |
| `pending` | `Created` 且没有规划 Agent | 未开始的手工任务，可以直接跑 |
| `closed_without_verification` | 已结束/取消但没有核验 | 历史缺口，不要重开 |
| `blocked` | 以上都不是 | 暂停、已有归属、进行中、失败或待核实——**需要人工核对，不能自动继续** |

所以「blocked」不是"出错了"，而是"系统拒绝替你决定"。`plan resume` 遇到 blocked 时不会改跑更早的一组（`src/cli/plan/history.rs:402-411`、`:548-554`）。

工作台和 `plan report` 在 `Next for task` 行给出同一条命令。已核验项查看原操作，尚未开始的项按原组接续，未核验就封存的项只查历史。阻塞项沿用下方的 `Next`，例如暂停后按当前交接序号恢复，丢失回执时先查原作业，完成交接后先核对当前许可。

## 规划视角的下一步（`Next`，`src/application/plan.rs:28-50`）

`Run`（可直接执行）· `Manual`（需要人写记录）· `Review`（可验收）· `Reconcile`（交接后只读核对）· `Inspect`（先查原作业）· `Stopped`（已暂停/结束）。计划预览和 `plan run` 的阻塞提示都来自这一处，不是另写的规则。

> 来源：事实（上述文件与行号）。本页只描述代码中的判定顺序；如果代码与此表不一致，以代码为准并修正本页。
