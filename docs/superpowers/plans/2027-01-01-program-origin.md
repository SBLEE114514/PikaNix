# P14 · 找到当前终端命中的程序 · 实施计划

> 给 Agent B。按 `superpowers:executing-plans` 或 `superpowers:subagent-driven-development` 逐项执行，用复选框交接进度。先看[团队分工与共同验收](../specs/2027-01-01-dsh-next-design.md)。

**目标**　没有 PikaNix 试用记录也能运行 `pikanix env which rg`，看清 PATH 的首个可执行文件、解析后的真实路径及其所在的 Nix Store 条目。

**实现思路**　把 `env verify` 已有的首个可执行文件判断抽出，两条命令复用。只看本进程的 PATH 和文件元数据，P15 直接调用 Rust 函数。回答范围限于本次路径观测。

**技术与依据**　Rust 1.89+、Clap 4、现有 Cargo 测试。[开发指引](../../../AGENTS.md)和[架构草案](../../design/architecture.md)第 1、2、5、10 节适用。

## 约束

手工本地 CLI。无须 HOME、任务、执行器或模型。既不注册受管能力，也不将 PATH 放入 Agent 上下文。不得调用目标、Shell、`which`、`nix`，不得扫描项目或解析启动脚本。保留[声明核验](../../guide/environments.md#核对效果与恢复)中 system 范围只查运行系统的 `sw/bin` 的行为。

## 独立复核重点

1. 前面有同名可执行文件时必须选它，不能偏好 Store 中较晚的文件。
2. 不可执行、断链、循环链接的处理沿用 `env verify`。无法判定顺序时停止。
3. 空 PATH 分量和相对目录按当前目录解释，PATH 缺失单独报错。
4. 控制字符与非 UTF-8 路径须安全展示。程序名不接受路径、通配符或 Shell 片段。
5. Store 外文件即使同名也不能推断包名。路径匹配不证明安装者、版本来源或程序可信。


## 任务 1　复用现有搜索顺序

**文件**　[路径核验](../../../src/nixos/environment.rs)及其单元测试。先把下列接口告知 C，C 在你的实现验收后接入。

```rust
pub(crate) struct Located {
    pub path: PathBuf,
    pub resolved: PathBuf,
}
pub(crate) fn locate(binary: &str) -> Result<Located>
pub(crate) fn store_root(resolved: &Path) -> Option<&Path>
```

- [x] 在原测试旁新增 `store_root_uses_the_first_exact_store_component`。用合成路径验证有效条目、相似前缀、非法哈希、嵌套目录、非 UTF-8 文件名。此函数只解析已规范化路径，不访问文件系统。

```rust
let root = Path::new("/nix/store/11111111111111111111111111111111-ripgrep-15");
assert_eq!(store_root(&root.join("bin/rg")), Some(root));
assert_eq!(store_root(Path::new("/tmp/nix/store/11111111111111111111111111111111-rg/bin/rg")), None);
assert_eq!(store_root(Path::new("/nix/store/bad-rg/bin/rg")), None);
```

- [x] 先用 `cargo test --locked --lib nixos::environment` 看到新接口缺失。将 `verify_first` 内的搜索抽为 `fn first_executable(dirs: impl IntoIterator<Item = PathBuf>, binary: &str) -> std::result::Result<Option<PathBuf>, PathBuf>`。返回首个命中、缺失或无法确定优先级的路径。保留 `accessat`、有效用户和原错误分类，`verify_first` 继续负责对照声明。
- [x] `locate` 接收 1–255 字节的单个 ASCII 程序名，首字符为字母、数字或下划线，后续可用上述字符及 `.`、`+`、`-`。该限制只作用于新查询。用 `env::var_os`、`env::split_paths` 和共享搜索。返回原命中及 `fs::canonicalize` 的结果。解析失败或检测到命中文件已更换时保留未知，不可改选后面的文件。结果仅代表本次观测。`store_root` 只取 `/nix/store/` 下第一层，复用 `domain::evidence::store_name` 校验，对条目以外的非 UTF-8 部分无需转字符串。
- [x] 重跑原先的 `the_first_executable_decides_and_no_untrusted_program_runs` 和新增测试。用 `cargo test --locked --test environment_cli` 核对原有 verify、reconcile、历史与声明。禁止通过修改测试进程的全局 PATH 来制造样例。

## 任务 2　提供只读入口

**文件**　[环境命令](../../../src/cli/env.rs)、[环境测试](../../../tests/environment_cli.rs)、[使用指南](../../guide/environments.md)、双语 README。与 P16 交接 `src/cli/env.rs`。

- [x] 写 `which_reports_the_first_hit_without_running_it_or_opening_state`，临时目录放两个同名程序，首个通过链接指向用绝对解释器和内建 `printf` 写标志文件的可执行脚本。先显式运行一份独立对照确认标志能写入，防止 PATH 不含外部命令时误通过。仅给子进程设置 PATH。把 `first`、`second`、`link`、`target`、`marker` 绑定到该夹具，使用下列断言。另核对状态目录未创建。

```rust
let result = s.cli(&["env", "which", "rg"]).env_clear()
    .env("PATH", std::env::join_paths([&first, &second]).unwrap()).output().unwrap();
let text = common::success(result);
assert!(text.contains(link.to_str().unwrap()) && text.contains(target.to_str().unwrap()));
assert!(!text.contains(second.to_str().unwrap()));
assert!(!marker.exists());
```

- [x] 写 `which_distinguishes_missing_and_uncertain_search`。用子进程 `current_dir`、空分量、相对目录、无执行位、断链和循环链接重放搜索。缺 PATH、没有命中或首个可执行文件无法核实应非零。用目录名中的换行、ESC 和非 UTF-8 字节检查转义。错误也不能原样打印控制字符或完整 PATH。对编码无法无损呈现的字节使用明确转义。路径输入、空名、通配符和夹带参数拒绝。
- [x] 运行 `cargo test --locked --test environment_cli which_`，先确认有效查询被旧版拒绝。在 `env::command` 增加 `which PROGRAM`，在 `env::run` 创建 `Store::local()` **之前**分派。输出标明仅代表进程 PATH，区分首个命中、解析后路径、Store 条目或 Store 外。Store 外的可靠命中返回 0。搜索失败不输出伪造的 Store 归属。
- [x] 重跑 `cargo test --locked --lib nixos::environment` 和 `cargo test --locked --test environment_cli`。在说明中区分程序名 `rg` 与试用工具名 `ripgrep`，解释别名、Shell 函数、包装脚本内部目标均不在判断范围。把接口、样例输出和反例交给 C。
