<p align="center">
  <a href="./docs/pikanix-icon.svg">
    <img src="./docs/pikanix-fruit-banner.png" width="100%" alt="PikaNix — 可演进，可恢复">
  </a>
</p>

<p align="center">
  <a href="./README.md">English</a> · <strong>简体中文</strong>
</p>

<p align="center">
  <strong>面向 NixOS 的 Agent 原生系统</strong><br>
  让每次系统变更都可预览、可验证、可接续、可恢复。
</p>

<p align="center">
  <a href="#快速上手">快速上手</a> ·
  <a href="#检查系统">检查系统</a> ·
  <a href="#计划与恢复">计划与恢复</a> ·
  <a href="#设计理念">设计理念</a> ·
  <a href="#路线图">路线图</a> ·
  <a href="#文档导航">文档导航</a>
</p>

**开发预览版** · Rust CLI · 适用于 `x86_64-linux` 的 NixOS 模块与 Flake

PikaNix 把每项任务的目标、授权和执行证据保存在本机。关闭会话、重启电脑或从 Pika Agent 手中接管工作后，你仍能查到原来的记录。默认关闭模型推理，不会自动下载模型，直接用命令行就能完成系统检查。

## 快速上手

在仓库根目录使用 Rust 1.89 或更高版本和 Cargo，查看系统代际检查的说明。这个示例无需启动执行器，也无需修改 NixOS 配置。

```sh
cargo build --locked
./target/debug/pikanix status
./target/debug/pikanix plan check --preview
./target/debug/pikanix capability list
./target/debug/pikanix capability show nixos.system-generations
```

`plan check --preview` 显示三项默认检查的读取范围、系统许可和手工规则。加 `--reuse` 可以先看是否有匹配的未完成组。两种预览都不会联系执行器。

`status` 列出本机保存的检查进度、当前用户的系统许可和执行器套接字状态。用 `status --all` 查看每项能力的系统配置和手工操作规则。`capability show` 中的 `Scope`、`Effect` 和 `Authorization` 分别说明操作范围、效果和授权要求。**这些命令不会创建任务或执行系统检查。** 首次查看 `plan history`、`task list` 或 `policy list` 也不会创建状态目录。

| 你想做什么 | 从这里开始 |
| --- | --- |
| 在临时目录创建可编辑的计划 | [预览本地计划](#预览本地计划) |
| 在已配置的机器上直接查看结果 | [检查系统](#检查系统) |
| 找到中断前的任务并继续 | [计划与恢复](#计划与恢复) |

### 预览本地计划

下面的示例会在新的临时目录里创建三个只读任务，保存计划并显示预览。示例结束后保留记录和计划文件，方便回看。整个过程停在授权和执行之前。

```sh
(
  set -eu
  umask 077
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  draft="$XDG_STATE_HOME/plan.json"
  "$p" plan create --read-only nixos.system-generations@1 \
    systemd.failed-services@1 nix.store-space@1 > "$draft"
  "$p" plan show "$draft"
  "$p" task list
  printf '计划文件位于 %s\n' "$draft"
)
```

三个任务都应显示 `Created`。如果尚未配置模块，出现 `System: blocked or unavailable` 属于预期情况，仍可查看操作范围和授权要求。要重新打开示例，可在单独的终端中把 `XDG_STATE_HOME` 设为上面输出的计划文件所在目录。

<details>
<summary>试一试手工记录构建、核验结果和产物引用</summary>

下面用任务所有者提供的示例证据记录一次构建。命令不会启动构建或打开报告。手工操作只有在核实上次尝试未执行后才能重试。

```sh
(
  set -eu
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  id=$("$p" task create --goal "构建当前项目" --scope "./" \
    --constraint "源码保留在本机" --acceptance "测试通过")
  "$p" action begin "$id" build --capability project.build --capability-version 1 --baseline rev-42
  "$p" action receipt "$id" build --attempt 1 --outcome succeeded --evidence job-17
  "$p" artifact add "$id" report --action build --attempt 1 --version 1 \
    --reference report-17 --retain-until 2000000000
  "$p" action verify "$id" build --attempt 1 --outcome succeeded --evidence tests-17
  "$p" task complete "$id" --through build --evidence review-17
  "$p" task show "$id"
)
```

</details>

## 检查系统

**这台机器有哪些地方需要关注？** 按[诊断指南](./docs/diagnostics.md)配置权限后，用 `pikanix status --ping` 确认当前用户的执行器能否响应。若只开放了部分检查，按提示选择对应命令。三项都已开放时，在交互终端运行下面的命令。后续示例假定 `pikanix` 已在 `PATH` 中。

```sh
pikanix plan check
```

命令依次检查**系统代际、失败的系统服务和磁盘空间**。遇到询问时，输入 `yes` 批准当前这一项，直接回车则跳过。匹配长期允许规则的检查可免去询问。跳过或受阻的项目显示 `Unknown`，其余检查继续。只想查空间时可运行 `pikanix plan check nix.store-space@1`。

先看 **Saved findings**，了解所选项目中哪些启动目标与运行系统不一致、多少项系统服务失败、哪个文件系统可用空间不足 10%。`verified` 表示查询结果已经核验，服务仍可能存在故障。用 `pikanix status` 随时回看最近一组摘要，无需重新检查。

> [!NOTE]
> `plan check` 默认在本机保存一组新任务、批准记录和结果。加 `--reuse` 可优先接续范围和顺序一致的检查。检查不会重启服务、修改启动设置或清理 Nix Store。

中途退出后，用 **`pikanix plan resume`** 继续最近未完成的一组。确认后只处理尚未开始的手工任务，逐项检查授权。已核验的结果保留原记录。用 `pikanix plan history` 查找其他组，或用 `pikanix plan report --last` 离线回看最近一组。本地脚本可用 [`pikanix plan report --last --json`](./docs/diagnostics.md#本地脚本读取检查摘要) 读取进度和结果摘要，输出省略服务名、路径与回执原文。

经常检查同一组项目时，可以[保存步骤](./docs/workflows.md#保存一次常用检查)。例如 `pikanix workflow register 巡检@1 --from-check 3` 保存第 3 组选定的步骤。以后用 `pikanix workflow check 巡检@1` 接续匹配的检查，或确认新建一组。授权和结果不会复制。

### 对比系统变更

- **构建前** · 用 `pikanix plan preview --config base-config.json new-config.json` 查看软件包、系统服务和启动设置的变化。用 flake 的 `lib.preview` [导出配置声明](./docs/diagnostics.md#在构建前查看配置声明)。
- **变更前** · 用 `pikanix plan preview current.json candidate.json` 比较[两份 Nix 闭包清单](./docs/diagnostics.md#变更前预览和变更后对比)，查看新增和移除的 Store 路径。
- **本机已构建** · 若两份系统产物都[发布了声明](./docs/diagnostics.md#从本机系统产物读取声明)，可直接用 `pikanix plan preview --from-store OLD_SYSTEM NEW_SYSTEM` 比较。变更后用 `pikanix plan diff 1 2 --from-store` 按检查组核对提交号、锁文件摘要和相关服务变化。
- **变更后** · 重新运行 `pikanix plan check`，用 `pikanix plan diff --last` 对比最近两组检查。加 `--candidate candidate.json` 可核对实际启动和运行的系统是否与候选一致。

需要跨重启接续时，先用 `pikanix plan track candidate.json` 保存基线，重启后运行 `pikanix plan verify`。试用期间可用 `plan verify --live`。本次启动的核验已完成，且恢复后仍未重启时才用 `plan verify --recovery`。若紧急回退时缺少核验结果，按提示单独检查。[跟踪指南](./docs/tracked-checks.md)说明了怎样区分运行系统、实际启动和服务状态。

服务可能已经停了，却没出现在失败列表里。[配置关键服务](./docs/diagnostics.md#检查指定的关键服务)后，用 `pikanix plan track --critical candidate.json` 让每次核验都带上这项检查。`running -> inactive` 表示 systemd 观察到服务从运行变为未活动。应用是否可用仍需另行验证。

如果两边的系统都发布了声明，可用 `pikanix plan preview --change 1 --from-store` 比较基线记录中的运行系统和原候选。下例中的 `1` 是基线组号。

想回顾整次变更，用 `pikanix plan report --change 1` 查看同一基线下的临时试用、重启与恢复记录。加 `--from-store` 可关联本机仍保留的系统声明。本地脚本可改用 [`--json` 读取各次核验摘要](./docs/tracked-checks.md#用脚本回看一次变更)。两种方式都不会重跑检查。

> [!WARNING]
> 管理员操作默认关闭。准备切换或回退时，加 `--preview` 可先看影响，不保存审批请求。[临时激活](./docs/activation.md)会立刻切换运行系统。[更改默认启动项](./docs/boot.md)会持久修改系统配置档和 EFI 分区，只支持特定的 systemd-boot 布局，不会自动重启。两者都可能执行特权脚本。每次变更和回退都需单独批准。管理员可用 [`pikanix activation recovery`](./docs/activation.md#查找回退目标) 分别检查当前可预览的运行时与启动回退选项，不会保存请求。

### 试用工具

[配置试用权限](./docs/environments.md)后，在终端运行 `pikanix env try jq` 或 `pikanix env try ripgrep`。系统会在离线沙箱中运行内置示例，并给出使用同一版本进入普通 Shell 的命令。

在声明目录的终端运行 `pikanix env keep 1`，把 `1` 换成试用任务号。可选择只试用 `temporary`、项目 `project`、个人 `user` 或全机 `system`。脚本预览要明确指定范围，例如 `--scope project`。加 `--apply` 并确认后，只会保存**一份新声明**。可信 Nix 配置可用 `lib.environment` 读取，安装与激活另行决定。应用后用新声明任务号运行 `pikanix env verify 2` 分别核对写入回执、声明文件和实际可用的程序。

忘记编号时，用 `pikanix env history` 找回试用和声明任务，或用 `pikanix env history jq` 只看 jq。用 `pikanix env show 1` 查看试用详情和原目录。回到该目录，`pikanix env reconcile --here` 可一次核对所有已记录声明，`pikanix env verify --here` 还会核对工具路径。回执未知时不会重试写入。

### 可用操作

[NixOS 模块](./nix/module.nix)默认关闭。管理员按操作分别配置允许使用的本地用户 ID。启用 Nix Flakes 后，在仓库根目录运行 `nix run .# -- capability list` 就能查看能力列表，无需启动执行器。

| 能力与版本 | 任务的精确范围 | 作用与限制 |
| --- | --- | --- |
| `nixos.system-generations@1` | `nixos:system-generations` | 对比本次启动的系统、当前运行系统和系统配置档。下次实际启动目标可能仍为未知。 |
| `systemd.failed-services@1` | `systemd:failed-services` | 列出失败的系统服务和可读到的结果码，不采集服务日志。 |
| `systemd.critical-services@1` | `systemd:critical-services` | 核对管理员指定的最多八个系统服务。用 `plan check systemd.critical-services@1` 单独检查。 |
| `nix.store-space@1` | `nix:store-space` | 查看文件系统容量、估算 Store 占用，不清理文件。 |
| `nixos.current-system@1` | `nixos:current-system` | 核验当前运行系统在 Nix Store 中的路径。 |
| `nix.build-probe@1` | `nix:probe` | 构建或复用固定的本地探针，核验输出、来源派生及内容。仅限测试配方，无法构建任意项目。 |
| `nix.try-jq@1` | `nix:try-jq` | 用固定版本的 jq 筛选内置 JSON。 |
| `nix.try-ripgrep@1` | `nix:try-ripgrep` | 用固定版本的 ripgrep 在内置文本中查找匹配行。 |
| `systemd.restart-user-service@1` | `systemd:restart-user-service` | 重启一个预先指定的**用户服务**，核实新实例已在运行。 |

> [!WARNING]
> 重启服务可能中断工作或改变应用数据。每次都需按任务单独批准并明确指定单元名，长期允许规则不能代替批准。诊断中列出的系统服务不属于这项修复的范围。

### 权限如何生效

每位用户的执行器都会核对调用者、任务、交接序号、资源范围、时限、基线和策略。同一 UID 下的程序共享信任边界。执行器不接受任意 Shell 命令或 Flake 地址。

- **查看权限** · 对核验当前系统路径的任务，运行 `pikanix policy explain TASK nixos.current-system --version 1`，将 `TASK` 替换为实际编号。受管操作默认询问，禁止优先于询问，询问优先于允许。
- **限定只读** · 在 `task create` 或 `plan create` 中加入 `--read-only`，只接受已注册的精确只读范围。自由文本约束供人核对，执行器无法自动强制落实。
- **逐项批准** · 单次批准绑定任务当前的交接序号和基线。确认计划只表示同意按该顺序推进，执行器仍会逐项检查授权。

## 计划与恢复

**保留原计划。** 如果执行途中关闭了终端，先用原账号和原状态目录运行 `pikanix task list`。把下表中的 `TASK`、`ACTION`、`ARTIFACT` 和 `FILE` 分别换成实际的任务编号、操作编号、产物编号和计划文件路径。

| 要核对的内容 | 命令 |
| --- | --- |
| 任务交给了谁，目前是什么状态？ | `pikanix task show TASK` |
| 操作有回执吗，效果核验过吗？ | `pikanix action show TASK ACTION` |
| 产物来自哪一次尝试？ | `pikanix artifact show TASK ARTIFACT` |
| 原计划还剩哪些步骤？ | `pikanix plan show FILE` |

如果缺少回执，先检查原作业，按[受管执行与恢复指南](./docs/managed-execution.md)核对未知结果，避免重复执行。确认可以继续后，将最近一次预览给出的完整确认值代入 `pikanix plan run FILE --confirm VALUE`。执行已保存的计划时，遇到阻塞就会停止，接续时跳过已核验的步骤。重新启动工作流会创建一组新任务。

<details>
<summary>会话、Pika Agent 与个人工作流</summary>

- **会话** · `pikanix session create` 返回会话编号。在 `task create` 中加入 `--session ID --agent pika`，即可关联会话并指定规划者。关闭会话会保留任务，显式移交会使旧执行资格失效。
- **规划** · 系统只内置 Pika Agent（`pika`）。`plan create` 和 `workflow start` 默认手工管理，加 `--agent pika` 才交给 Pika。用 `plan export 1 2` 按任务编号顺序重建草稿。将 `pikanix agent plan 1 2` 中的编号换成已交给 Pika 的只读任务编号，输出保存到新文件，核对顺序后再执行。可按需使用[本地 GGUF 模型](./docs/local-plans.md#可选的本地模型排序)建议支持的操作或调整顺序。
- **工作流** · 用 `pikanix workflow register check@1 nixos.current-system@1 nix.store-space@1` 保存固定版本的步骤，用 `pikanix workflow show check@1` 查看定义。要开始新一轮工作，将 `pikanix workflow start check@1` 的输出保存为新的计划文件。
- **外部提案** · `pikanix proposal catalog` 默认列出当前系统路径核对，加 `--include-diagnostics` 可列出[三项诊断](./docs/external-proposals.md#允许建议只读诊断)。用 `proposal review --only` 限定审阅的能力和版本。审阅不读取任务状态，也不会启动或隔离外部客户端。

</details>

<details>
<summary>本地数据、升级与回退</summary>

任务保存在 `$XDG_STATE_HOME/pikanix/tasks.json`。环境变量未设置或使用相对路径时，默认目录为 `~/.local/state/pikanix/`。工作流保存在同目录下的 `workflows.json`。请另行保存计划文件，不要将凭据写入命令参数或证据。

受管操作至少需要任务格式 v3，创建会话或指定 Agent 至少需要 v4，保存规则或批准需要 v5，新建检查组需要 v6，首次跟踪变更需要 v7，试用授权、试用结果和环境声明需要 v8。关键服务的规则、批准、观测和检查组需要 v9。管理员激活日志独立使用格式 1，首次保存持久启动请求或按新交接序号准备回退时使用[格式 2](./docs/boot.md#日志与兼容)。升级时会逐字节备份原文件。请同步升级 CLI、模块和执行器，保持执行协议 v2 一致。降级前保留完整状态目录与计划，按[迁移指南](./docs/task-progress.md#升级备份和回退)在副本中核对备份，避免重放历史操作。

</details>

## 设计理念

PikaNix 直接复用 NixOS 模块、Nix Store、派生、Flake 和系统代际。[架构草案](./Agent-native-NixOS-v0.8.md)希望让用户直接选择操作或采纳 Agent 建议时，都能沿用同一组任务、授权与恢复记录。下图展示目标架构，包含规划中的桌面入口。

```mermaid
flowchart TD
    U["命令行 · 图形界面 · Agent 界面"] --> D["直接选择操作"]
    U --> A["请 Agent 提出建议"]
    A --> D
    D --> T["核对任务和预期影响"]
    T --> G["通过网关逐项核验授权"]
    G --> E["执行器复核范围和基线"]
    E --> N["NixOS · Nix · systemd"]
    N --> R["记录回执与核验结果"]
    R -->|接续| T
```

**Agent** 负责规划，**会话**保存交互上下文，**服务**可以长期监听并触发工作。每个**任务**有独立的目标和授权，**操作**记录每次尝试及结果，**产物**记录版本和来源。持有编号本身不授予访问权限。

## 路线图

**已有能力** · P6 支持系统检查和单独授权的用户服务重启。P7 增加检查历史与中断接续。P8、P9 支持复用只读检查和离线对比。P10、P11 支持管理员临时切换、在符合条件的 UEFI 系统上更新 systemd-boot 默认项、单独批准回退和跨重启核验。P12 支持试用 jq 和 ripgrep，按范围保存声明。

**目标场景** · [一次跨重启的 NixOS 更新](./Agent-native-NixOS-v0.8.md#一次跨重启的系统更新)

预览差异 → 构建候选系统 → 用户确认应用 → 重启后接续核验 → 如有异常，定位问题并选择恢复方案。

| 规划阶段 | 用户能做什么 |
| --- | --- |
| **P8 · 统一入口** | 澄清范围后，从 CLI 操作或采纳 Agent 建议，沿用同一组任务和授权检查。 |
| **P9 · 差异预览** | 对比配置与系统代际，查看软件、服务和启动目标的预期变化。 |
| **P10 · 受控激活** | 构建候选系统，核对实际差异，只激活获批的构建。 |
| **P11 · 验证与恢复** | 重启后核对实际启动的系统和服务，必要时另行批准回退并复查。 |
| **P12 · 环境管理** | 先临时试用，再选择是否写入项目、个人或全机配置。 |

各阶段不设交付期限。验收时都要确认关闭 AI 仍可操作、权限不会自动扩大、中断后不会重复执行。

长期方向包括桌面集成、受管第三方客户端、服务自动化、用户掌控的长期记忆和可跳过 AI 配置的 ISO 安装向导。

## 文档导航

| 阅读入口 | 主要内容 |
| --- | --- |
| [系统诊断与修复](./docs/diagnostics.md) · [受管执行与恢复](./docs/managed-execution.md) | 模块配置、用户权限、检查报告、重启恢复和虚拟机验收 |
| [临时激活](./docs/activation.md) · [启动与回退](./docs/boot.md) · [跟踪变更](./docs/tracked-checks.md) | 管理员审批、用户复查、区分实际效果和回执 |
| [工具试用与声明](./docs/environments.md) | 临时试用、选择项目或用户范围、接入全机配置与核验程序路径 |
| [任务进度与恢复](./docs/task-progress.md) · [本地计划](./docs/local-plans.md) | 回执、数据迁移、任务移交、计划编辑和本地推理 |
| [个人工作流](./docs/workflows.md) · [外部提案](./docs/external-proposals.md) | 固定依赖版本、比较修订和离线审阅 JSON |
| [架构草案 v0.8](./Agent-native-NixOS-v0.8.md) · [P5 体验审核](./docs/p5-review.md) | 设计原则、验收场景和 P6 的改进背景 |

## 参与贡献

PikaNix 是独立的早期项目。欢迎提交架构建议、NixOS 集成反馈和小范围改进。请先阅读[开发与验证指引](./AGENTS.md)，尽量让每项改动都能独立验证。

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
```

用 `nix flake check` 运行[六项检查](./nix/checks.nix)，覆盖软件包、CLI、模块、构建探针、配置预览和工具声明。该命令不会启动虚拟机。

请在具备 `kvm` 和 `nixos-test` 特性的构建机上单独运行相关虚拟机测试。已有缓存时，加 `--rebuild` 可重新执行。

| 验证场景 | 命令 |
| --- | --- |
| [用户间隔离、权限和重启接续](./nix/vm-test.nix) | `nix build .#vm-test --no-link -L` |
| [临时激活、回退和中断的检查](./nix/activation-test.nix) | `nix build .#activation-test --no-link -L` |
| [初始系统闭包、UEFI 启动和恢复](./nix/boot-test.nix) | `nix build .#boot-test --no-link -L` |
| [工具试用、声明和恢复](./nix/environment-test.nix) | `nix build .#environment-test --no-link -L` |

## 许可证

可任选 [MIT](./LICENSE-MIT) 或 [Apache-2.0](./LICENSE-APACHE) 许可证使用本项目。

<p align="center">
  <a href="./README.md">English</a> · <a href="#快速上手">返回快速上手</a>
</p>
