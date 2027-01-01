# P13 · 找到上一次相同范围的检查 · 实施计划

> 给 Agent A。按 `superpowers:executing-plans` 或 `superpowers:subagent-driven-development` 逐项执行，用复选框交接进度。先看[团队分工与共同验收](../specs/2027-01-01-dsh-next-design.md)。

**目标**　用户刚查了失败服务，即使两次之间另查过空间，一条命令也能找对前后两组，离线看变化。

**实现思路**　用 `plan diff --previous [GROUP]` 选择一对普通组，复用现有差异和证据输出。默认锚点是最后创建的组，指定编号时以那一组为准。确认或接续资格与选取历史记录分开。

**技术与依据**　Rust 1.89+、Clap 4、现有 Cargo 测试。[开发指引](../../../AGENTS.md)和[架构草案](../../design/architecture.md)第 1、2、5、10 节适用。

## 约束

不调用执行器、模型或实机服务，不写状态。仍允许 `plan diff BEFORE AFTER` 和 `plan diff --last` 比较不同范围。沿用[诊断指南](../../guide/diagnostics.md)对未完成、缺证据和列表截断的处理。此处的“上一次”只按建组顺序，不比较任务完成时间。

## 独立复核重点

1. 同能力集合但顺序不同不得匹配，普通工作流创建的同序检查可以匹配。
2. 最近的匹配组未完成、暂停或已取消时仍展示那一组，缺项不从更早的结果补齐。
3. 锚点后又新增组，指定锚点的结果应保持不变。
4. 跟踪组有独立的基线和阶段。不得悄悄换成其他锚点或把跟踪组当普通前组。
5. 无匹配、未知编号、未知能力版本和参数冲突不应输出半份报告。


## 任务 1　同一份快照内选出两组

**文件**　[命令](../../../src/cli/plan.rs)、[差异](../../../src/cli/plan/diff.rs)、[检查组](../../../src/storage/json/checks.rs)、[差异测试](../../../tests/check_diff_cli.rs)、[跟踪测试](../../../tests/tracked_checks_cli.rs)。

- [x] 在 `tests/check_diff_cli.rs` 新增 `previous_uses_creation_order_and_exact_steps`，仿照 `groups` 用真实 `plan create --read-only` 分配任务，保存合法的 v6 组。令 1、3、5 为失败服务单项，2 为多项，4 为空间单项。保留第 3 组未核实。断言下列关系，读取前后任务文件字节相等。

```rust
let previous = s.ok(&["plan", "diff", "--previous"]);
assert_eq!(previous, s.ok(&["plan", "diff", "3", "5"]));
assert!(previous.contains("Unknown"));
assert_eq!(s.ok(&["plan", "diff", "--previous", "3"]), s.ok(&["plan", "diff", "1", "3"]));
assert_eq!(s.ok(&["plan", "diff", "--last"]), s.ok(&["plan", "diff", "4", "5"]));
```

- [x] 用 `groups` 已有的两组反序步骤验证找不到前组，再加一组同序步骤证明可匹配。分别暂停、取消最近的匹配任务，仍与显式编号比较结果一致。补 `previous_rejects_invalid_selection_before_output` 覆盖首组、编号 0、越界、同时传 `--last` 或两个位置参数、损坏版本。所有错误都应返回非零且 stdout 为空，冲突参数在解析期返回 2。
- [x] 在 `tests/tracked_checks_cli.rs` 用现有跟踪数据构造“普通、跟踪、普通”三组同序步骤。`previous_excludes_tracked_checks` 验证普通锚点跨过跟踪组。最后一组是跟踪组或显式指定它时失败，提示 `plan report --check GROUP`。先运行 `cargo test --locked --test check_diff_cli --test tracked_checks_cli previous_`，确认成功路径因缺少参数失败。
- [x] 在 `diff.rs` 用 `pub(super) enum Selection { Pair(u64, u64), Last, Previous(Option<u64>) }` 替代 `run` 的第二个参数。Clap 用正整数可选值，区分没有传入 `--previous` 和传入但省略组号。原位置参数在未选两种标志时仍要求成对出现。保留 `--config`、`--candidate`、`--from-store` 原有组合规则，只有明确使用这些选项才读附加输入。
- [x] 在 `CheckGroup` 提取 `pub(crate) fn same_steps(&self, other: &Self) -> bool`，复用 `require_same_steps` 的有序能力比较，保留原跟踪校验。版本在解码时已校验。已有 `diff::previous` 专用于跟踪核验，保留原签名和调用。新增 `pub(super) fn previous_ordinary(groups: &[CheckGroup], anchor: &CheckGroup) -> Option<u64>` 从较早的普通组倒序找首个匹配。跟踪锚点由调用方拒绝并指向其原报告。只读一次 `planning_snapshot`。不得套用只找未完成组的 `history::matching`。
- [x] 重跑两套测试，核对附加选项可用时与显式两组输出一致。在临时副本故意把筛选暂换成取相邻两组，第一条断言必须失败。恢复并复验。

## 任务 2　让用户发现正确的命令

**文件**　[执行器 VM](../../../nix/vm-test.nix)、[结果展示](../../../src/cli/plan/history.rs)、[终端测试](../../../tests/check_history_cli.rs)、[诊断指南](../../guide/diagnostics.md)、双语 README。与 C 顺序合并 `src/cli/plan.rs`。

- [x] 写 `previous_hint_is_pinned_to_the_reported_check`，使用 `terminal::run` 和 `local_socket`。只建一组时无对比提示。用普通显式 `plan check systemd.failed-services@1` 再新建同范围组。模拟套接字只能证明写入后的提示，输出须含 `pikanix plan diff --previous 2`。再建其他组后照抄该提示，仍比较 1 和 2。验证没有额外任务、查询或重新批准。
- [x] 运行 `cargo test --locked --test check_history_cli previous_hint_`，先确认缺提示。随后在 `history::show_result` 用当前快照和任务 1 的 `diff::previous_ordinary` 判断，匹配时才附一行带实际组号的命令。保持 `--json` 和 `--last` 行为。说明接续原组不会产生第二次观测，想刷新时另行新建。
- [ ] 重跑 `cargo test --locked --test check_history_cli --test check_diff_cli --test tracked_checks_cli --test workflow_cli`。在 `nix/vm-test.nix` 的单选验收之后，复用已完成的失败服务组，先创建一组不同范围检查，再新建同范围组。按报告中的实际编号验证 `--previous` 与指定两组的结果一致，`--last` 仍取相邻组。比较前后任务文件、服务回执不变。交给集成人一段实际输出并运行 `nix build .#vm-test --no-link -L`。
