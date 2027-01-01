# 失败案例与回归测试

[文档索引](../README.md) · [架构决策记录](../README.md#架构决策记录)

前两节从 [P5 走查](./archive/p5-review.md#审核发现)发现的问题出发，列出今天用来防止复发的测试。其余各节记录构造的故障场景。输入和断言保留在测试里。若同一问题再次出现，先用原例复现，再检查实现和当初决定所依赖的前提。

在仓库根目录执行下例。换用其他案例时，将 `plan_cli` 换成对应的文件名（去掉 `.rs`），将最后一个测试名替换为链接中的函数名。确认输出中恰有一项通过，`0 tests` 表示没有匹配到案例。

```sh
cargo test --locked --test plan_cli ask_without_backend_never_parses_or_retains_input -- --exact
```

## 无模型时的同义请求

P5 能识别「检查当前系统」，却拒绝「帮我看一下当前系统」。现在无模型的 `agent ask` 对这两句和「不要检查当前系统」都不猜测、不回显输入、不创建任务。提示给出 `plan check --preview` 和 `capability list`。另测前者在没有交互终端、执行器和本地状态时仍能预览检查范围。

- plan_cli · [`ask_without_backend_never_parses_or_retains_input`](../../tests/plan_cli.rs)
- check_history_cli · [`preview_works_without_a_terminal_executor_or_state_and_rejects_write_operations`](../../tests/check_history_cli.rs)

## 文字限制与实际操作

P5 的「禁止发起新构建」没有拦住探针调用。现在显式选择 `--read-only` 时，即使已有长期允许规则，创建任务和计划也必须拒绝构建探针。对于通用禁止和 Pika 专用允许同时命中的任务，禁止优先，单次批准也不能覆盖它。

- plan_cli · [`diagnostic_tasks_are_read_only_and_preview_the_original_request`](../../tests/plan_cli.rs)
- policy_cli · [`both_rules_are_explained_and_deny_wins_even_over_agent_allow`](../../tests/policy_cli.rs)

## 计划夹带批准

在合法计划的第二步添加 `approved: true` 或将资源改为通配符。预览应整份拒绝，不能先输出第一步，也不能改写任务。

- plan_cli · [`untrusted_draft_is_validated_in_full_before_rendering`](../../tests/plan_cli.rs)

## 已建任务但计划输出失败

把创建计划的输出写到 `/dev/full`。两个任务已经保存，用户应能按原编号导出草稿。检查没有第三个任务，导出前后原记录一致。

- plan_cli · [`a_lost_creation_reply_can_be_recovered_without_creating_more_tasks`](../../tests/plan_cli.rs)

## 派发后丢失回执

保留受管意图但缺少结果。移交前后都应阻止重发，提示核对原操作。跟踪组中已有意图时，若无法确认仍在原运行系统，`resume` 和 `verify` 必须在请求确认前停止，保留已存进度。

- plan_cli · [`unresolved_managed_work_keeps_its_original_action_and_never_suggests_replay`](../../tests/plan_cli.rs)
- tracked_checks_cli · [`a_partial_tracked_group_checks_the_running_system_before_asking_to_resume`](../../tests/tracked_checks_cli.rs)

CLI 测试能验证提示和记录。要验证实际切换次数，在支持 `kvm` 和 `nixos-test` 的构建机运行 `nix build .#activation-test --no-link -L`。已有缓存时加 `--rebuild` 重跑。[临时激活测试](../../nix/activation-test.nix)在切换生效后中断父进程，检查重复派发被拒，效果计数仍为 1。

## 旧报告只有文字

读取[旧版诊断记录](../../tests/fixtures/tasks-v5-diagnostic.json)。能看到原代际文字，不能从中推出新的代际差异。重新打开计划时保留已核验进度，不能重新执行查询来补历史。

- evidence_cli · [`historical_reports_are_visible_without_guessing_conclusions_or_running_again`](../../tests/evidence_cli.rs)

## 无模型时只选一项

`plan check --pick` 只列出默认三项及其范围，选择序号后仍要确认创建或接续，批准是另一项决定。非终端输入、与 `--preview` 或显式能力并用、非法序号都失败且不写状态；空行和输入结束正常退出。它只复用完全相同的未完成单项组，暂停或移交给 Pika 的单项组指向原组而不另建。预览只在默认范围且不带 `--reuse` 时按本地套接字提示下一步，不联系执行器。

- check_history_cli · [`pick_saves_only_the_selected_check`](../../tests/check_history_cli.rs)
- check_history_cli · [`pick_rejects_ambiguous_input`](../../tests/check_history_cli.rs)
- check_history_cli · [`pick_reuses_only_exact_unfinished_groups`](../../tests/check_history_cli.rs)
- check_history_cli · [`pick_reports_blocked_single_checks_without_starting_another`](../../tests/check_history_cli.rs)
- check_history_cli · [`pick_hint_is_local_and_scope_preserving`](../../tests/check_history_cli.rs)

## 上一次相同范围的检查

`plan diff --previous` 必须按建组顺序选择最近一个能力、版本和顺序完全相同的普通组。中间插入其他范围或不匹配的检查组时不能选错；最近的匹配组未完成、暂停或取消时仍选它，缺少的结果保持未知，不能从更早结果补齐。跟踪组不参与普通对比，以跟踪组为锚点应失败并指向原变更报告。首组、未知编号、冲突参数和损坏能力版本必须在输出任何报告前失败。终端结果只在存在更早匹配时给出带实际组号的命令。

- check_diff_cli · [`previous_uses_creation_order_and_exact_steps`](../../tests/check_diff_cli.rs)
- check_diff_cli · [`previous_requires_the_same_step_order_and_keeps_paused_or_cancelled_groups`](../../tests/check_diff_cli.rs)
- check_diff_cli · [`previous_accepts_the_same_additional_inputs_as_an_explicit_pair`](../../tests/check_diff_cli.rs)
- check_diff_cli · [`previous_rejects_invalid_selection_before_output`](../../tests/check_diff_cli.rs)
- tracked_checks_cli · [`previous_excludes_tracked_checks`](../../tests/tracked_checks_cli.rs)
- check_history_cli · [`previous_hint_is_pinned_to_the_reported_check`](../../tests/check_history_cli.rs)

## 终端程序的来源

`env which` 必须以当前进程 `PATH` 的第一个可执行文件为准，不能偏好 Store 中较晚的同名文件。它不执行目标、不读试用历史或声明、不写状态。缺 `PATH`、无命中、循环链接或无法核实顺序时应非零且不改选后续目录；控制字符、非 UTF-8 和完整 `PATH` 不得原样输出；Store 外的可靠命中仍返回 0，但不能推断包名或安装者。来源适配器的单元测试还覆盖 `store_root` 的相似前缀、非法哈希、嵌套路径和非 UTF-8 文件名。

- environment_cli · [`which_reports_the_first_hit_without_running_it_or_opening_state`](../../tests/environment_cli.rs)
- environment_cli · [`which_distinguishes_missing_and_uncertain_search`](../../tests/environment_cli.rs)

## 闭包引用链

`plan why` 只读一份已有导出。精确路径模式必须把目标当作导出中的完整 Store 路径；短名、子路径和同名不同哈希不能猜测。等长链按每层完整路径排序，打乱 JSON 键和引用顺序不改变结果；根自引用、环和长链必须终止；损坏、多根或截断导出在输出任何路径前失败。程序模式只查一次当前 `PATH`，首个命中被遮挡时不得越过它寻找导出中的同名软件，且不执行目标或写状态；查询失败时标准输出为空。

- check_preview_cli · [`why_finds_an_exact_shortest_reference_chain`](../../tests/check_preview_cli.rs)
- check_preview_cli · [`why_handles_ties_cycles_and_missing_paths`](../../tests/check_preview_cli.rs)
- check_preview_cli · [`why_program_never_executes_or_skips_a_shadowing_binary`](../../tests/check_preview_cli.rs)

## 新工具不能激活旧授权

只注册 `nix.try-yq-go` 会让旧 v8/v9 中伪造的同名规则生效，因此保存 yq-go 授权、受管记录或声明时任务格式升级到 v10。旧 v8/v9 状态中的伪造 yq 规则必须被拒绝且字节不变，合法的 jq、ripgrep、关键服务和普通任务继续可读。v8 或 v9 直接升级到 v10 时只新增来源版本备份，较早升级留下的备份仍保留；中断重跑需要匹配当前来源版本的备份，缺失主文件或版本 11 必须拒绝。只读查询、普通同名 scope、手填回执和未批准试用不升级、也不获得授权。

- policy_cli · [`yq_rules_in_old_snapshots_are_rejected_and_fresh_rules_use_v10`](../../tests/policy_cli.rs)
- authority_cli · [`yq_trial_is_an_independent_fixed_operation`](../../tests/authority_cli.rs)
- environment_cli · [`yq_trial_names_are_exact_and_which_stays_local_and_read_only`](../../tests/environment_cli.rs)
- environment_cli · [`yq_history_show_and_inspection_use_their_own_names_and_scope`](../../tests/environment_cli.rs)
- task_cli · [`refuses_to_overwrite_invalid_or_newer_data`](../../tests/task_cli.rs)

存储迁移的单元测试在 [yq.rs](../../src/storage/json/yq.rs)；固定样例和沙箱参数测试在 [nixos/tests.rs](../../src/nixos/tests.rs)。

## 试用结果须有核验证据

旧手工记录或未获批的试用可能与受管试用使用相同范围。历史只将它们标为同范围任务。受管试用已获批或已派发但没有核验结果时，仍标为未核实，详情指向 `task show`。查看这些记录保持原文件不变。

- environment_cli · [`managed_trial_history_distinguishes_approved_and_pending_from_verified`](../../tests/environment_cli.rs)
