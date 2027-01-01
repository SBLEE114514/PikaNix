# 开发进度

当前工作区包含 P13–P16 的本地实现和 P17 的研究记录。文档按 GitHub 快照 `b051fc3` 的结构维护。当前可用范围见[实现状态](./docs/status.md)，引入版本和持久格式见[版本与兼容](./docs/reference/compat.md)。

## 已有进展

- 单项检查可通过 `plan check --pick` 接续原任务。P13 的 `plan diff --previous` 按能力、版本及顺序选择上一组普通检查。
- P14 的 `env which` 定位当前 PATH 命中的程序。P15 的 `plan why` 从已有导出读取引用链。
- P16 新增受管的 yq-go 试用及显式声明采用。相关受管记录使用 v10，旧格式中的同名规则不能获得新授权。
- P17 暂缓接入候选列举，继续显示 `reclaimable=unknown`。隔离来宾的实测范围见[空间研究](./docs/design/store-space-study.md)。

## 已完成

- G0 在 `feature/task-core` 启用格式检查与工作区测试 → [查看首跑结果](https://github.com/SBLEE114514/PikaNix/actions/runs/53075257706)。
- [PR #2](https://github.com/SBLEE114514/PikaNix/pull/2) 同步 yq-go 试用和声明采用的条件 → [合并后检查](https://github.com/SBLEE114514/PikaNix/actions/runs/53077917212)核对双语示例与十项能力登记。
- P1 S1 可用 `pikanix tui --once --plain` 离线回看检查组和任务 → `cargo test --locked --test tui_cli --test progress_cli` 核对首次查看、逐项进度、未知回执和移交提示。
- 按 [Git 交付规则](./AGENTS.md#git-交付)通过 SSH 将 S1 快进推送到 `feature/task-core` → [GitHub Actions](https://github.com/SBLEE114514/PikaNix/actions/runs/53080325347) 核对提交 `20a1a0c` 的测试与文档检查。
- P1 S2 从登记表选择单项预览，复用检查组许可与手工规则 → `cargo test --locked --test tui_cli` 核对十个版本、拒绝规则以及零写入。
- P1 S3 在工作台逐项审阅并接续检查，独立手工任务复用策略解释和原执行器 → `cargo test --locked --test tui_cli --test check_history_cli` 核对拒绝、接续和未决操作。
- P1 S4 恢复视图按组内进度提示原操作、接续或人工核对命令 → `cargo test --locked --test tui_cli` 核对四个分支、交接前后和单任务审阅。
- P1 S5 在 80 列纯文本终端显示完整正文和未知回执，保留整条核对命令 → `cargo test --locked --test tui_cli --test progress_cli` 验证两个单帧参数、中文长目标与交接提示。
- P2 A1 `status --next` 与 `task show` 共用下一步命令 → `cargo test --locked --test status_cli` 逐字核对六种 `Next`、首次查看和已核对仍未知的回执。
- P2 A2 `status` 首三行区分有问题、无问题和含未知结果的步骤 → `cargo test --locked --test check_diff_cli status_` 核对空记录、全核验及混合缺口的快照。
- P2 A3 通过单项 `plan check --reuse` 直接读到运行系统路径，无需传递计划文件和编号 → `cargo test --locked --test compare_cli seven_manual_steps_collapse_to_three` 核对离线结果，再用 `vm-test` 同名场景比对七步手工路径和三次调用。
- P4 C1 八个坏计划按文档编号核对实际拒绝和证据限制 → `cargo test --locked --test bad_plans`，另用执行器测试核对交接前后均未重放。
- P4 C2 五份旧任务夹具和十二种合法手工回执、核验组合直升 v10 → `cargo test --locked --test migration_cli` 比较完整语义和备份原字节，断言非法输入读写均失败。
- P4 C3 写到备份、操作意图、回执各自一半时注入 `SIGKILL` → `cargo test --locked --lib sigkill_mid_write` 核对临时文件、重开进度、两次重试和原字节备份。
- P4 C4 在 CI 核对相对链接、锚点、能力表行数及每项版本和范围 → `python3 -B tools/test_check_docs.py -v` 验证断链和登记错误会被拒绝，构建后用 `python3 tools/check_docs.py ./target/debug/pikanix` 核对仓库。
- P5 I1 用 `proposal review --json` 读取整份提案的接受或拒绝结论 → `cargo test --locked --test proposal_cli` 核对完整对象、退出码、隐私边界和原有人读行为。
- P5 I2 逐项说明[JSON 输出与披露范围](./docs/reference/json-output.md) → `cargo test --locked --test proposal_cli --test check_diff_cli --test tracked_checks_cli` 核对结论、摘要和嵌套报告的实际字段。
- P6 E1 英文 README 链接[能力表](./docs/reference/capabilities.en.md)、[任务状态](./docs/reference/task-states.en.md)和[最小验证清单](./docs/design/minimal-checks.en.md) → 比对 `capability list` 的版本与范围，并在临时目录复现四态及 `missing receipt` 拒绝。
- 修复 [E1 首跑](https://github.com/SBLEE114514/PikaNix/actions/runs/53094857622)中测试目录撞名 → `cargo test --locked --test evidence_cli` 用同一时间戳创建两份隔离状态，核对写入和清理互不影响。
- P6 E2 英文 README 首屏提供单命令只读演示 → `cargo run --quiet --locked -- plan check --preview` 在无策略的新账号下复核三项操作、许可和原样输出，不创建状态目录。
- P3 [ADR 0003](./docs/adr/0003-diagnostic-evidence.md) 确定诊断观测的兼容边界 → 核对旧库只读、按需升级、原字节备份、中断恢复和回退条件。
- P3 N2 本机失败服务详情显示结果、重启次数与主进程退出时间 → `cargo test --locked --test check_diff_cli service_` 核对旧记录、离线详情、脱敏摘要与中断备份。
- P3 N1 空间详情按不同 Store 目标统计持久 GC 根，保留 `reclaimable=unknown` → `cargo test --locked --lib gc_roots` 和 `cargo test --locked --test check_diff_cli root` 核对去重、未知、零值、旧库直升和备份。
- P3 N3 按已批准的 [ADR 0004](./docs/adr/0004-program-origin.md) 逐任务核对运行系统程序的 Store 输出与直接包声明 → `cargo test --locked --lib origin` 核对解析、授权和中断，`cargo test --locked --test program_origin_cli --test check_diff_cli` 检查预览、离线回看、拒绝伪造与备份。用 `vm-test` 核对清单指纹、跨挂载拒绝和交接。

## 下一步

- 按[程序来源指南](./docs/guide/diagnostics.md#核对系统程序来源)复核已交付范围。已点名的 P3 项目到此为止，禁止进入 P7。

## 未决问题

- 本轮无待裁定项。程序查询不能证明安装者、源码仓库或实际构建输入。

## 本轮验证

N2 与 N1 已分别通过工作区、Nix、虚拟机和 [N2 CI](https://github.com/SBLEE114514/PikaNix/actions/runs/53115220926)、[N1 CI](https://github.com/SBLEE114514/PikaNix/actions/runs/53120953783)。[N3 提案 CI](https://github.com/SBLEE114514/PikaNix/actions/runs/53121885899) 通过后作者批准实施。N3 按需保存任务 v13，旧程序拒绝写入，v12 备份在隔离副本中可读。下表仅记录 P13–P17 的验证结果。

| 检查 | 当前工作区结果 |
| --- | --- |
| Rust 格式、编译检查、构建和严格 Clippy | 通过。 |
| `cargo test --workspace --locked` | 宿主与 Nix 发布构建各通过 410 项。 |
| `python3 tools/check_docs.py ./target/debug/pikanix` | 42 份文档和 31 条回归测试引用通过检查。双语上手示例、只读计划、53 种命令形式和 10 项能力登记均已核对。 |
| 本地操作走查与离线复验 | 临时状态目录中的手工任务走完四个预期状态。P13 复验 40 个历史锚点，P15 复验 80 张合成引用图。 |
| yq-go 格式兼容 | 用支持九项能力的旧 CLI 和本轮构建复验 v8、v9 到 v10。旧格式中的同名规则被拒绝，备份匹配后可接续，旧程序拒绝读写 v10。 |
| Flake 检查 | 完整命令因内存压力中止。同一源码快照的 7 个检查目标均已分项构建通过。 |
| 工具环境与执行器 VM | 环境 VM 11 个场景通过，执行器 VM 22 个场景通过。 |
| UEFI 启动 VM | 14 个场景通过，包括初始闭包核对、启动目标修改和恢复。 |
| 临时激活 VM | 默认运行方式会因测试环境中的 Store 属主失败。用同一快照构建的驱动在项目既有的隔离 UID 映射下复跑，10 个场景通过。 |

Nix 初次打包在直接执行测试脚本夹具时遇到 `Text file busy`。两处对照步骤改由 `/bin/sh` 读取脚本，仍核对目标程序能写出标记和查询命令没有运行它。相关测试套件并行复跑 8 次均通过。

[本地自检](./docs/design/minimal-checks.md)列出无需 Nix 的操作路径。[参与贡献](./README.zh-CN.md#参与贡献)列出文档命令和隔离来宾入口。旧的来宾结果只适用于各自的输入快照。
