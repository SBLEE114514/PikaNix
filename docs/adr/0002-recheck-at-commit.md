# ADR 0002 · 授权在提交边界重新计算

**背景**：预览与提交之间存在时间窗口。用户的长期规则、任务批准、交接序号、输入基线都可能在这段时间里变化。如果把预览时的判断带进提交，等于用过期结论执行特权操作。

**选项**：A 预览时判定一次，提交沿用该判断。B 每次派发前重新读取任务、规则、基线和时限，逐项重算。C 只在写操作上重算，只读操作沿用预览。

**决定**：B。`check()` 复核归属、交接序号、`input baseline changed`、时限（`src/application/execution.rs:161-181`）；`approve()` 复核范围与基线，关键服务还要求审阅过具体名单（`:304-341`）；`reserve()` 复核 `owner, task or handoff mismatch` 与 `check_scope`（`:397-416`），并拒绝在旧基线或未决操作上继续（`:434`、`:468`）。决策由 `decide()` 现算，不读调用方自报的"已批准"。

**后果**：一次派发要多次读盘、读策略；错误信息必须区分"未批准"与"基线变了"，否则用户会误以为改一次规则就够；预览永远不能承诺可执行；测试必须模拟"批准之后有人改了规则"（`src/application/execution/tests.rs:576`、`:604`）。代价是每条新能力都要接入同一组核验点，否则会绕过。

> 来源：事实（`src/application/execution.rs:161-181,304-341,397-434,468`、`src/domain/policy.rs:62-72`、`src/application/execution/tests.rs:604`）；「选项」段为推断——A 在早期草稿中出现过（`docs/design/archive/p5-review.md:35-45` 记录的走查正是沿 A 走漏的），C 为重建替代。

---

*上一篇：[ADR 0001](./0001-receipt-vs-verification.md) · [任务状态表](../reference/task-states.md)*
