# 无模型时单独检查失败服务并接续原任务 · 实施计划

> 2027-01-01 已接受。下文保留交给 dsh 时的基线和验收步骤，末尾分别记录首次交付和独立复验。

**目标**　用户在已配置的 NixOS 终端中运行一次 `pikanix plan check --pick`，看懂范围并选出失败服务检查，无需手写能力版本、任务号或 JSON。中途退出后再选同一项，能接续原任务。

**设计**　只增加一个可选的终端入口。序号从现有三项默认检查生成，选择完成后复用现有 `plan check --reuse`。选择、同意创建或接续、允许执行是三个独立决定。新入口省掉的是手工拼接能力名、版本和接续参数的步骤。

**对照路径**　当前命令为 `pikanix plan check --reuse systemd.failed-services@1`。本地已用伪终端和模拟套接字核对过，包含该能力的多项组不会被拆开复用，单项任务暂停或移交给 Pika 后也不会创建替代任务。新入口应保持这些行为。真实执行见任务 3 的待验收场景。

**技术与依据**　Rust 1.89+、Clap 4、现有伪终端测试和 NixOS VM。先读[开发指引](../../../AGENTS.md)、[架构草案](../../design/architecture.md)第 1、2、5、10 节、[第一次反思](../../design/review-01.md)和[诊断指南](../../guide/diagnostics.md)。

## 交接边界

- 基线为 `feature/task-core` 的 `09fff97` 加本地未提交修改。先运行 `git status --short`、`git diff`、`git diff --cached`。特别保留 `src/cli/plan.rs` 中的无模型提示、两份 README 的文档检查说明和 `nix/boot-test.nix` 的独立改动。不要覆盖整份文件。
- 系统仍只内置 Pika Agent。手工检查不分配 Agent，不下载模型，不调用远程推理，不按短语猜意图。沿用现有依赖、授权、存储和 JSON 报告。保留普通 `plan check` 的新建语义和所有脚本入口。
- 只交付本轮本地差异和验证记录。不要顺带提交、推送、修改宿主机配置或启动项。测试服务故障只在虚拟机中制造。

## 优先复核的五个反例

| 输入或场景 | 应观察到的结果 | 验证位置 |
| --- | --- | --- |
| 管道送入序号和多个 `yes` | 非终端被拒，不能批准或建任务 | 任务 1 |
| 空行、输入结束、越界或夹带其他操作 | 可以安全退出，无默认执行项 | 任务 1 |
| 已存在包含失败服务的多项检查 | 不拆组、不借用其中一项的授权 | 任务 1 |
| 匹配的单项任务被暂停或移交 | 指向原组，不另建一组绕过阻塞 | 任务 1 |
| 先建任务但跳过执行，再接续 | 检查组和任务编号保持，最终只有一次已记录的执行尝试 | 任务 3 |

## 任务 1　用一次选择进入现有审阅流程

**修改**　[命令定义](../../../src/cli/plan.rs)、[交互检查](../../../src/cli/plan/check.rs)、[检查组测试](../../../tests/check_history_cli.rs)。复用 [HEALTH](../../../src/application/plan.rs)、[既有匹配逻辑](../../../src/cli/plan/history.rs)和[伪终端工具](../../../tests/common/terminal.rs)。

- [x] **先复现。** 运行 `cargo build --locked` 和 `./target/debug/pikanix plan check --help`。基线没有 `--pick`。若已有等价实现，用下面的验收项找缺口，避免重复增加入口。
- [x] **先写失败测试。** 在 `tests/check_history_cli.rs` 使用 `State::new()`、`local_socket(&s)` 和 `terminal::run`。让套接字存活到测试结束。用下面的核心断言覆盖选项 2，另对 1 和 3 核对对应能力。菜单也会打印其他能力名，实际范围要查保存的结构化记录。

```rust
// pick_saves_only_the_selected_check
let args = ["plan", "check", "--pick"];
let (status, text) = terminal::run(&s, &args, "2\nyes\n");
assert_eq!(status.code(), Some(1)); // 模拟套接字不能完成检查
assert!(text.contains("Create a new check as owner?"));
let report: serde_json::Value =
    serde_json::from_str(&s.ok(&["plan", "report", "--last", "--json"])).unwrap();
assert_eq!(report["steps"].as_array().unwrap().len(), 1);
assert_eq!(report["steps"][0]["capability"], "systemd.failed-services");
assert_eq!(report["steps"][0]["version"], "1");
assert_eq!(report["progress"]["pending"], 1);
assert_eq!(s.ok(&["task", "list"]).lines().count(), 1);
```

- [x] **补边界测试。** `pick_rejects_ambiguous_input` 覆盖非终端、与 `--preview` 或显式能力参数并用、`0`、`4`、`yes` 和 `2 3`。这些输入应失败。空行、EOF 和选 2 后拒绝建组应正常退出。每例都断言 `!s.file().exists()`。运行 `cargo test --locked --test check_history_cli pick_`，先看到预期失败，不能接受筛选出 0 项。
- [x] **实现最小入口。** 在 `plan::command()` 的 `check` 子命令增加布尔选项 `--pick`，与 `preview`、`pin` 冲突。允许显式带 `--reuse`，效果相同。在 `check.rs` 新增 `fn pick_one(out: &mut impl Write) -> Result<Option<Capability>>`。读取前调用 `require_terminal()`。按 `plan::HEALTH` 原顺序列出序号、名称、版本和 `description()`，显示只读范围、确认后会保存本地记录、回车退出。刷新输出后只读一行。仅接受列出的单个序号，空行或 EOF 返回 `None`。
- [x] **把选择交给已有流程。** 在 `check::run` 中，取消时直接返回，选中时调用 `start(out, &store, vec![cap], true, None)`。不自行建任务、匹配历史、签发批准或联系执行器。保留 `start` 对只读、终端、执行器和并发变化的检查。长期允许规则仍可免去任务批准，菜单输入本身不能批准。
- [x] **证明接续没有改变范围。** 增加 `pick_reuses_only_exact_unfinished_groups`。先建立包含失败服务和空间检查的两项组，选 2 后拒绝创建，原记录不变。再建失败服务单项未完成组，带 `--pick --reuse` 选 2 应出现原组的 `Resume check #`，拒绝接续后记录不变。
- [x] **验证阻塞。** 分别用两份独立状态，在单项任务上执行 `task revoke ID --after 0` 和 `task handoff ID --after 0 --to pika`。从报告读取实际任务号。每次控制操作完成后才保存 `fs::read(s.file())` 作为对照。再次选 2 时必须指向原组并报告阻塞，文件逐字节不变。运行 `cargo test --locked --test check_history_cli`，新旧用例全部通过，包括并发变更与已核验步骤跳过测试。

## 任务 2　让用户从无模型预览找到入口

**修改**　`src/cli/plan/check.rs`、`tests/check_history_cli.rs`、[诊断指南](../../guide/diagnostics.md)、[英文 README](../../../README.md) 和[中文 README](../../../README.zh-CN.md)。使用任务 1 的入口，不改 `agent ask` 的解释规则。

- [x] **先写 `pick_hint_is_local_and_scope_preserving`。** 对未指定能力且不带 `--reuse` 的 `plan check --preview`，没有执行器套接字时断言输出含 `pikanix status --all`。有同用户套接字时断言含 `pikanix plan check --pick`。显式范围或 `--preview --reuse` 均不显示改选其他范围的提示。仿照现有 `UnixListener` 测试断言没有连接，状态文件未创建或内容不变。先运行 `cargo test --locked --test check_history_cli pick_hint_ -- --nocapture` 确认失败。
- [x] **只在普通预览成功后补一行。** 复用 `crate::gateway::socket_present()`，只读本地元数据。说明单选需要交互终端和可用执行器，不能把套接字存在写成已经就绪或已经授权。原来的三项预览、空白账户和非交互预览继续可用。
- [x] **同步双语示例。** 在交互检查段用行内命令说明 `pikanix plan check --pick`，保留原快速上手代码块。说明仅匹配完全相同的未完成单项组。原先做的是多项检查时，用 `pikanix plan resume` 接续整组。已完成的结果用 `pikanix plan report --last` 回看。
- [x] **复验。** 运行 `cargo test --locked --test check_history_cli`、`cargo build --locked` 和 `python3 tools/check_docs.py ./target/debug/pikanix`。核对两份 README 的新命令均通过 CLI 帮助检查。文档检查脚本来自本地修改，若接手副本缺失该文件，记录差异，勿自行重写它。

## 任务 3　在 NixOS 虚拟机走完一次中断接手

**修改**　仅在 [nix/vm-test.nix](../../../nix/vm-test.nix) 末尾添加独立场景，沿用 Alice、`script -qec` 和 `pikanix-broken.service`。不要打乱已有场景依赖的检查组编号。

- [x] **建立失败状态。** 复用现有失败服务场景，在虚拟机内让该测试服务失败，`finally` 中复位。用 Alice 的默认询问策略执行 `pikanix plan check --pick`，依次输入 `2`、`yes`、`no`。应保存一项任务，跳过批准，命令返回非零。读取 `plan report --last --json` 记下 `check` 和 `steps[0].task`。
- [x] **从原编号验证接续。** 再选 2，同意接续并批准。用同一份报告接口核实下列结果。用 `action show TASK services` 核对尝试，复查报告后原回执不变。检查前后用 `systemctl show pikanix-broken.service --property=InvocationID --value` 核对同一非空实例，并确认单元仍为失败状态。仅凭仍为失败状态，无法排除重启后再次失败。

```python
assert before["progress"]["pending"] == 1
assert before["steps"][0]["finding"]["kind"] == "unverified"
assert after["check"] == before["check"]
assert len(after["steps"]) == 1
assert after["steps"][0]["task"] == before["steps"][0]["task"]
assert after["steps"][0]["finding"]["kind"] == "failed_services"
assert after["steps"][0]["finding"]["total"] == 1
assert after["progress"]["verified"] == 1
assert alice(f"action show {after['steps'][0]['task']} services").count("Attempt ") == 1
```

- [x] **运行验收。** 仓库根目录执行下列检查。最后一条需要具备 `kvm` 和 `nixos-test` 的构建机。若环境缺失，报告实际阻塞及未验证结论，不能用模拟套接字或 Flake 求值代替真实虚拟机结果。

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --locked
python3 tools/check_docs.py ./target/debug/pikanix
git diff --check
nix flake check
nix build .#vm-test --no-link -L
```

## 交付给维护者

列出本轮改动、验证命令和未验证项。附一段去掉敏感信息的操作记录，标出何时首次写盘、何时逐项授权、如何确认沿用原任务。区分记录中的尝试次数与实际进程调用次数。若能安排首次使用者，让对方只看快速上手，完成「只查失败服务，跳过批准后再接手」。记录需要提示的地方。没有真实用户参与时，只报告命令行为，保留易用性判断。

> 执行状态（2026-12-31）：任务 1、2 已完成并经本地测试与文档检查验证。任务 3 的场景已写入 `nix/vm-test.nix`，但本机缺少 `nix` 命令和 `/dev/kvm`，未运行虚拟机验收，也未运行 `nix flake check`。其余验收命令均已执行。

**独立复验（2027-01-01，北京时间）。** 修正虚拟机脚本同名冲突、非法输入测试和授权及接续说明后，381 项 Rust 测试、7 项 Flake 检查、21 个 KVM 来宾场景通过。确认新建后才保存任务，跳过批准保留待办。再次选择后沿用原组和任务，回执一次尝试，复读不变，失败服务实例未更换。另在隔离环境用记录调用的替身确认一次观察包含 `list-units` 和 `show`。真实首次使用者走查尚未进行。
