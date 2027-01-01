# P15 · 解释 NixOS 闭包为何包含某个输出 · 实施计划

> 给 Agent C。按 `superpowers:executing-plans` 或 `superpowers:subagent-driven-development` 逐项执行，用复选框交接进度。先看[团队分工与共同验收](../specs/2027-01-01-dsh-next-design.md)。

**目标**　从 `plan preview` 里的完整 Store 路径，或由 PATH 命中的 `rg`，追到导出的系统根。让用户能核对升级前后哪条依赖链带入了它。

**实现思路**　`pikanix plan why CLOSURE.json STORE_PATH` 只读一份已有导出。`pikanix plan why CLOSURE.json --program rg` 再复用 [P14](./2027-01-01-program-origin.md) 定位程序。两条路径共享引用链查询和渲染。程序模式另列本机观测。

**技术与依据**　Rust 1.89+、Clap 4、现有 Nix 闭包解析器与测试夹具。[开发指引](../../../AGENTS.md)和[架构草案](../../design/architecture.md)第 1、2、5、10 节适用。

## 约束

只接受[现有闭包格式](../../system/changes.md#变更前预览和变更后对比)。继续使用 `Closure::read` 的大小、条目数、单根以及可达性检查。禁止自动导出、执行 Nix、求值项目、启动目标、访问网络或保存任务。`--program` 使用当前进程的 PATH，导出可能来自另一台机器或不同时间。

## 独立复核重点

1. 同名不同哈希不能互换，输入短名、子路径或缺失目标不应猜测。
2. 根引用自身、图中有环或链很长时仍须终止。根本身的路径只有一个节点。
3. 存在等长链时，打乱 JSON 的键和引用数组顺序不能改变答案。
4. 缺引用、重复的条目路径或已解析字段（`narSize`、`narHash`、`references`）、第二个根、非法系统输出或截断文件不能打印部分链；额外元数据按映射忽略，不承诺拒绝其中的重复键。
5. PATH 前面是用户包装器或另一版本时不得越过它去寻找导出中恰好存在的软件。


## 任务 1　给精确路径解释一条最短链

**文件**　[闭包适配器](../../../src/nixos/closure.rs)、[预览测试](../../../tests/check_preview_cli.rs)、[预览输出](../../../src/cli/plan/preview.rs)、[命令](../../../src/cli/plan.rs)。先做适配器，接命令时同步 A 对 `diff` 的修改。

- [x] 在 `tests/check_preview_cli.rs` 增加 `why_finds_an_exact_shortest_reference_chain`。已有 `closure(OLD, REMOVED)` 恰好包含根自引用和两条有效边。以 `State::new()` 初始化 `s`，断言顺序、完整路径及无状态副作用。让输出中的每个节点独占一行，便于核对。

```rust
fs::write(s.0.join("a.json"), closure(OLD, REMOVED).to_string()).unwrap();
let out = s.cli(&["plan", "why", "a.json", SHARED])
    .env_clear().current_dir(&s.0).output().unwrap();
let text = common::success(out);
let nodes: Vec<_> = text.lines().map(str::trim).filter(|s| s.starts_with("/nix/store/")).collect();
assert_eq!(nodes, [OLD, REMOVED, SHARED]);
assert!(text.contains("Unverified"));
assert!(!s.file().exists());
```

- [x] 新增 `why_handles_ties_cycles_and_missing_paths`，构造两条等长路径和一条更长路径，按每层引用的完整路径升序取第一条最短链。交换引用顺序后逐字相同。再测可达子环、根目标、长链和哈希不同的同名目标。复用现有损坏导出输入，错误要求非零、stdout 为空。先跑 `cargo test --locked --test check_preview_cli why_` 看到合法输入失败。
- [x] 给 `Closure` 增加 `pub(crate) fn reference_chain(&self, target: &str) -> Result<Vec<&str>>`，返回借自闭包的根到目标完整路径。先验证精确成员。用 `VecDeque` 广度优先遍历已排序的 `references`，入队时记首次前驱，逆向还原一次。避免递归、枚举所有路径或给每个节点复制整条链。
- [x] 接 `plan why`，在 `preview.rs` 添加 `pub(super) fn why(out: &mut impl Write, export: &Path, target: &str) -> Result<()>`。先解析并构造整条链，再输出“未核实的导出”、引用边数和路径。目标不存在只说明不在该导出中，不能推断未安装、可回收空间或配置责任人。
- [x] 运行 `cargo test --locked --test check_preview_cli`。保留 `plan preview` 原输出。提交给集成人一份手工推导出唯一最短链的夹具和实际结果。
- [x] 第二轮修订：明确重复键校验范围为顶层条目路径与已解析字段（`narSize`、`narHash`、`references`）；额外元数据按映射忽略。新增确定性测试 `duplicate_keys_reject_entry_paths_and_known_fields_but_ignore_extra_metadata`。

## 任务 2　让用户直接输入程序名

**依赖**　等 B 交付 `nixos::environment::locate`、`Located.resolved` 和 `store_root`。同一份 CLI 测试，另在 [环境 VM](../../../nix/environment-test.nix) 中验真实路径。更新[系统变更说明](../../system/changes.md)和双语 README。

- [x] 写 `why_program_never_executes_or_skips_a_shadowing_binary`。在 Store 外的临时 PATH 放一个执行时会写标志文件的 `rg` 脚本。有效导出中也包含 ripgrep。首个命中位于 Store 外时非零，无标志、无结果链。未指定目标、同时给两种目标、指定路径却传入可执行文件子路径时均拒绝。
- [x] 先运行 `cargo test --locked --test check_preview_cli why_program_`，确保至少一个断言区分未知参数和有效参数下的查找失败。用 Clap 必选互斥组表达 `STORE_PATH` 与 `--program NAME`。后者仅调用一次 `locate`，仅用该结果的 `store_root`。路径模式不读 PATH。两者共用任务 1 的 `why`，不解析 `env which` 的文字。程序模式先将链写入 `Vec<u8>`，成功后把本机首个命中、解析后路径和 Store 条目作为单独一段放在导出证据之前。复用 P14 的安全显示，不重复搜索。查询失败时 stdout 为空。
- [x] 在 `nix/environment-test.nix` 末尾追加独立场景，使用已有固定 `ripgrep` 的输出及其 `bin/rg`，给普通用户设定受控 PATH。使用标明为测试数据的合法最小闭包，目标键取该真实输出。断言 `--program rg` 分别标明本机路径和未核实的导出，链部分与精确路径得出的节点相同。再让用户脚本遮挡该程序，核对未执行也未穿透。演示真实导出时沿用现有指南的 `nix path-info` 步骤，禁止把合成图称为实机系统关系。
- [x] 第二轮修订：核对路径搜索观测、执行权限、解析目标和最终展示的文件身份绑定；区分 `/nix/store` 内无法识别条目与 Store 外路径。补充确定性单元测试，并用审核 probes 对照修复前后输出；环境 VM 证据仍以下一项为准。
- [ ] 重跑定向测试和 `nix build .#environment-test --no-link -L`，记录命中、未命中及遮挡三种结果。在指南解释 `A → B` 只表示导出中 A 引用了 B，最短链可能不唯一。后续 P16 追加场景时保留这里的测试。
