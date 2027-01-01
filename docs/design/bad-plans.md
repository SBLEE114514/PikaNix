# 坏案例

[文档索引](../README.md) · [反例集](./anti-patterns.md) · [任务状态表](../reference/task-states.md)

这里记**具体的错误输入**和**它实际被什么挡住**。与[反例集](./anti-patterns.md)的分工：反例集写"哪种思路是错的"，本页写"这条输入换成什么会出事、拦它的是哪一行"。

每条都来自代码、测试或已归档的真实走查。**没有来源的案例不写在这里。** 状态只有两种：已被规则拦住、未被拦住（待补规则）。

运行 `cargo test --locked --test bad_plans` 复现[八个编号案例](../../tests/bad_plans.rs)。单独核对一条时，在命令末尾加对应编号，如 `bad_plan_0005`。0001 和 0008 的测试只覆盖可以强制的边界。

---

## 0001 · 用自由文本写"禁止构建"

- **输入**：`task create --goal "查看上次构建结果" --scope nix:probe --constraint "禁止发起新构建"`
- **实际输出**：约束只进记录；范围为 `nix:probe` 的计划照样把探针排进执行队列。
- **期望行为**：可强制的手段是 `--read-only`（只接受已注册的只读范围，含构建/重启会在建任务前整批拒绝），或换一个只读范围的任务。自由文本约束在执行器里没有任何读入点。
- **来源**：`docs/design/archive/p5-review.md:35-45`（走查记录：模拟的 `nix-store` 收到 `--realise`）。
- **状态**：**部分拦住**——`--read-only` 能拦住，自由文本本身永远拦不住。
- **复现**：`cargo test --test plan_cli diagnostic_tasks_are_read_only_and_preview_the_original_request`

## 0002 · 先写核验、后补回执

- **输入**：`action begin 1 build …` 之后直接 `action verify 1 build --attempt 1 --outcome succeeded --evidence check-1`
- **实际输出**：命令失败，任务保持 `InProgress`。核验必须是"对某条回执的判断"，没有回执就没有可判断的对象。
- **期望行为**：`missing receipt`（`src/domain/action.rs:69`）。顺序固定：intent → receipt → verification → acceptance。
- **来源**：`src/domain/action.rs:64-75`、`tests/progress_cli.rs:82-95`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test progress_cli task_needs_both_verification_and_explicit_acceptance`

## 0003 · 把 `unknown` 当成核验结论

- **输入**：`action verify 1 build --attempt 1 --outcome unknown --evidence guess`
- **实际输出**：拒绝。核验必须给出确定结论（成功/失败/未执行），`unknown` 只属于回执。
- **期望行为**：继续保留 `NeedsReview`，由人查原作业；系统不提供"大概成功"这个选项。
- **来源**：`src/domain/action.rs:23-30`、`tests/progress_cli.rs:146`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test progress_cli lost_or_conflicting_receipts_cannot_replay_work`

## 0004 · 换一个作业编号再报一次成功

- **输入**：回执已记录为 `unknown / timeout`，再提交 `action receipt 1 build --attempt 1 --outcome succeeded --evidence new-job`
- **实际输出**：拒绝。同一操作同一次尝试只认第一条回执，后来的不会覆盖，也不会被当成"重跑后的新结果"。
- **期望行为**：要重跑就先证明上次未执行（`not-run`），用 `action retry --after 1` 登记第二次尝试。
- **来源**：`tests/progress_cli.rs:142-145`、`src/domain/action.rs:155`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test progress_cli lost_or_conflicting_receipts_cannot_replay_work`

## 0005 · 用旧交接序号提交结果

- **输入**：任务已 `task handoff 1 --after 0`（序号变 1），旧的执行实例仍带 `--handoff 0` 提交。
- 用旧序号批准或再次交接，CLI 报 `stale handoff sequence`。执行器内部拒绝旧序号核对请求的原因是 `owner, task or handoff mismatch`。两种请求都不能写入。
- **期望行为**：新执行者重新核对并要求新批准，旧实例的迟到写入永远进不来。
- **来源**：`src/domain/task.rs:204`、`src/application/execution.rs:317`、`tests/authority_cli.rs:42-70`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test authority_cli revoke_resume_and_handoff_require_the_current_generation`

## 0006 · 把服务重启放进计划或写成长期允许

- **输入**：`plan create systemd.restart-user-service@1`，或 `policy set systemd.restart-user-service --version 1 --decision allow`
- **实际输出**：两种都被拒。重启每次都必须单独批准并写明单元名，长期允许规则不能覆盖它。
- **期望行为**：`policy approve … --unit demo.service` 单次批准；同一任务不允许安排第二次重启。
- **来源**：`src/domain/policy.rs:24-30`（`check_for`）、`tests/plan_cli.rs:586-627`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test plan_cli restart_never_enters_a_plan_or_standing_allow`

## 0007 · 未决操作上换一个新编号重试

- **输入**：受管操作已派发但回执缺失（`NeedsReview`），用户新建操作名再跑一次同样的能力。
- 交接前，新旧两个编号在执行器内部都被 `outstanding operation; inspect before handoff` 拦住。交接后尝试派发，新编号触发 `not eligible to begin work`，原编号触发 `unresolved action requires handoff and reconciliation`。网关把这些内部错误统一为 `Denied`。计划预览保留原操作编号。
- **期望行为**：先 `task handoff --after N` 冻结旧实例，再 `capability reconcile` 只读核对；真正的重试要先证明上次未执行。
- 见 `src/domain/policy.rs:117`、`src/application/execution.rs:430-447` 和[执行器测试](../../src/application/execution/tests.rs)中的 `lost_result_needs_explicit_fencing_and_readonly_reconciliation`。
- **状态**：已被规则拦住。
- **复现**：`cargo test --test plan_cli unresolved_managed_work_keeps_its_original_action_and_never_suggests_replay`

## 0008 · 拿声明里的提交号断言"构建可复现"

- 读到 `pikanix-declarations.json` 的 `configurationRevision=a…` 与 `lockSha256=1…`，据此认为运行系统就是这份源码构建的。
- **实际输出**：这两个值只是**构建时写进去的声明**。工作树有未提交改动、输入被覆盖或构建参数不同，结论就是错的，而且看不出错。
- **期望行为**：目前**没有拦截**。声明只能证明声明内容；要复查来源需独立核对主机仓库、锁文件和实际构建参数。
- **来源**：`docs/system/changes.md`（"从本机系统产物读取声明"一节）、`nix/module.nix:138-146`。
- **状态**：**未被拦住（待补规则）**——属于"证据的证明力"问题，不是校验器能解决的。
- `bad_plan_0008` 验证本地声明副本不能作为 `--from-store` 的系统产物。运行 `cargo test --locked --lib matching_declarations_do_not_verify_effective_build_inputs`，核对两个标识相同时仍显示实际构建输入未经核实。构建来源仍需独立核对。

---

## 加案例的标准

1. 能写出**最小输入**，不是"某次操作感觉不对"。
2. 能指出**拦截点**（文件 + 行号），或明确写下"没有拦截点"。
3. 至少有一个可运行的复现方式；没有的话必须说明为什么不能自动化。
