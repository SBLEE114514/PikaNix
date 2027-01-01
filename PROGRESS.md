# PROGRESS

> 这是进度锚点，不是文档。**每次会话结束前更新一次**，其他时候不要改。状态的事实来源是 [`docs/status.md`](./docs/status.md)，冲突以它为准。

## 已完成（可验收的单元）

1. **9 项受管能力可用，逐项有精确范围**。验收方式：`nix run .# -- capability list` 输出九条 `能力名@版本 + scope`，与 [`docs/reference/capabilities.md`](./docs/reference/capabilities.md) 一致。
2. **任务状态机与回执/核验分离**。验收方式：`cargo test --test progress_cli` 通过；其中 `task_needs_both_verification_and_explicit_acceptance` 覆盖 `Created → InProgress → NeedsReview → ReadyForAcceptance → Completed`。
3. **检查组可以离线回看**。验收方式：`plan report --last --json` 输出 `kind=saved_check, schema=1`，含 `verified/pending/blocked` 三个计数，不需要执行器。
4. **变更跟踪与跨重启核验**。验收方式：`plan track` 建基线、`plan report --change N --json` 输出 `saved_change`，四类字段（`boot`、`matches_candidate`、`running_matches_baseline`、`failed_services_on_same_system`）齐全。
5. **管理员入口默认关闭**。验收方式：`nix/module.nix` 的 assertion 使 `enable=true` 但名单为空时执行器只装不授权；`nix flake check` 覆盖模块断言。
6. **文档权威分工**。验收方式：[`docs/README.md`](./docs/README.md) 的「权威分工」表覆盖全部现行页面，状态/能力/版本/反例各有唯一归属页。

> 说明：以上 6 条由 AI 依据代码与测试文件整理，**在当前环境没有运行过 `cargo test`**（沙箱无 cargo）。第一次在有工具链的机器上请先跑 `cargo test --workspace` 再确认这 6 条。

## 下一步

1. 在有 cargo 的机器上跑 `cargo test --workspace` 和 4 个 VM 测试，把 [`docs/status.md`](./docs/status.md) 的「验证依据」逐条打勾，或删掉不成立的条目。
2. 决定坏案例要不要变成可运行测试（`tests/bad_plans.rs`）。现在的 [`docs/design/bad-plans.md`](./docs/design/bad-plans.md) 靠 8 条既有测试复现，够用但会随测试改名而失效。
3. 加一个文档自检（相对链接 + 锚点），避免每次改标题就静默断链。

## 未决问题

- **术语双轨**：「临时切换」与「临时激活」并存（13 处 / 8 处），第二篇 ADR 之后的文档统一还没做。
- **第 3 篇 ADR 缺依据**：`deny > ask > allow` 只用枚举序实现，弃选方案在代码里没有痕迹，写成 ADR 有一段会是重建的，暂不写。
- **`docs/guide/diagnostics.md` 章节顺序**仍是「先讲怎么读结果、再讲怎么产生结果」，读者顺序反了，改动面较大，押后。
- **中英 README 双份全文**：任何规则改动要写四遍，尚未定合并策略。

## 我理解到哪了

- 系统不判断"作业成功没成功"，它只保证**记录不撒谎**：回执是外部作业的说法，核验是我的判断，两者分开存，缺一个就是 `NeedsReview`。[待你确认：这条是不是你现在最不放心的地方]
- `blocked` 不是错误码，是"系统拒绝替你决定"。判据只有四个：没核验 → `pending`；已结束没核验 → `closed_without_verification`；其余 → `blocked`。[待你确认：能否不看文档讲出这四个分支]
- 授权不能复用：预览通过≠能执行，批准了也可能因为基线变了被拒，换了交接序号旧实例就永远进不来。[待你确认：这条我只看懂了 `check()` 一处，`reserve()` 那一段还没吃透]
- 我现在能自己说清的只有状态机；执行器那一层（`src/application/execution.rs` 553 行）只能跟到 `check()`，后面的 `submit()` 与 `record()` 还没读。[待你确认：这是不是真实进度]
- 坏案例里我最没把握的是 0008（声明 ≠ 可复现）：它不是代码问题，而是"证据能证明什么"的问题，我不确定该归到设计还是文档。[待你确认]

> 来源：事实（代码、测试与 `docs/status.md` 的对应关系）+ 推断（「我理解到哪了」是依据你已提出的问题重建的草稿，每句已标 `[待你确认]`，请改成你自己的话）。
