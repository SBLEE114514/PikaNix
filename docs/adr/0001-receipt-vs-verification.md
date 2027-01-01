# ADR 0001 · 回执与核验分开记录

**背景**：一次受管操作的效果由外部作业产生，系统只能观察到它的结果。如果只存一个"成功/失败"字段，回执丢失时只能猜，而猜错的代价是重复执行或错误验收。

**选项**：A 单一 `outcome` 字段，收到回执即定论。B 回执与核验分开保存，各自带 `evidence`，状态由二者共同推出。C 只存核验，把回执当作核验的一部分由人工合并。

**决定**：B。`Attempt { receipt, verification }`（`src/domain/action.rs:47`），状态由 `step()` 只看 `verification` 推出（`:53-60`），而 `validate()` 要求核验必须引用一条已存在的回执，否则报 `missing receipt`（`:64-75`）。

**后果**：回执存在但未核验一律是 `NeedsReview`，系统不会替你判成功；同一操作要写两次记录；核验不能为"没记录过的回执"背书；验收（`task complete`）仍需第三次记录。受管操作丢失回执时先查原作业。确认原执行器无法继续后，再交接并按原编号只读核对。

> 来源：事实（`src/domain/action.rs:23-75`、`src/domain/task.rs:137-158`、`tests/progress_cli.rs:82`）；「选项」段为推断——代码只保留了胜出方案，A/C 是按同一问题重建的替代路径。

---

*下一篇：[ADR 0002 · 授权在提交边界重新计算](./0002-recheck-at-commit.md) · [任务状态表](../reference/task-states.md)*
