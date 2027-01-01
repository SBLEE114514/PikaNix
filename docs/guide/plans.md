# 本地计划与工作流

[文档索引](../README.md)

本地计划由用户管理。无需模型就能创建任务、导出计划、核对权限和接续工作。直接检查本机时，在已配置权限的终端运行 `pikanix plan check`，按提示完成[交互检查](./diagnostics.md)，无需准备计划文件。

| 目的 | 入口 | 对任务的影响 |
| --- | --- | --- |
| 为选定操作创建任务 | `plan create` 或 `workflow start` | 默认手工管理，加 `--agent pika` 将新任务交给 Pika 规划 |
| 查找和回看检查组 | `plan history` 或 `plan report --last` | 从本地记录汇总结果，旧任务仍可用 `plan report 1 2 3` |
| 接续最近未完成的检查组 | `plan resume` | 在终端确认后逐项核权，沿用原任务并跳过已核验项 |
| 复用已命名的只读步骤 | `workflow check 名称@修订号` | 审阅范围相同的未完成检查，或确认创建新的手工任务 |
| 从已有任务恢复计划 | `plan export 1 2` | 按给出的编号顺序导出，不修改任务归属、进度或授权 |
| 让 Pika 为已有只读任务生成计划 | `agent plan 1 2` | 只接受归 Pika 的任务，默认保持输入顺序，可显式选择本地模型排序 |
| 用自然语言请求只读建议 | `agent ask --local-model /path/to/model.gguf` | 只预览建议，不创建任务 |

初次使用可以[创建手工任务](#确认建任务)，或先在[临时目录里演练接手](#用两个任务试一遍)。经常重复的步骤可以保存为[固定版本的工作流](#复用固定版本的工作流)。外部工具生成的建议请先用 [proposal review](./proposals.md) 单独审阅。第三方提案不含本地任务引用，不能交给 `plan run`。

## 确认建任务

下例在当前状态目录中创建两个独立的手工任务，并将计划保存到新文件。只读限制针对系统操作，本地仍会保存任务和后续回执。

```sh
draft=$(mktemp) &&
  pikanix plan create --read-only nixos.current-system@1 nix.store-space@1 > "$draft" &&
  pikanix plan show "$draft" &&
  printf 'Plan saved in %s\n' "$draft"
```

如需让 Pika 负责新任务的规划，创建时加 `--agent pika`。`agent ask` 建议的创建命令包含这个选项，手工管理时请去掉它。限定 Pika 的长期规则只匹配归 Pika 的任务。选择规划者本身不会授予权限或启动推理。可加 `--session ID` 关联开放会话。

每次运行 `plan create` 都会分配新编号，所有选择通过校验后一起写入。如果终端断开或计划写出失败，先用 `pikanix task list` 查找原编号，再用 `pikanix plan export 1 2` 重新导出到新文件。请按期望的步骤顺序换成实际编号。每项任务的范围须唯一匹配受支持的能力。导出适用于手工和 Pika 任务，也能恢复含固定构建探针的旧计划。导出不执行操作，不能从任务还原未保存的顺序调整。

导出[变更跟踪组](../system/changes.md)的任务仍受原检查组约束。运行系统或启动边界不匹配时，`plan show` 会说明原因，省略该项的派发命令和整组确认参数。`plan run` 在开始第一步前检查所有待执行的跟踪项。已核验的步骤保留历史结果，不会在新系统上重做。

## 逐项执行与接续

执行需要原账号、原状态目录、已配置的 [NixOS 模块与执行器](../system/execution.md)。以下假定任务编号为 1 和 2，交接序号均为 0。

> **先核对文字约束。** 手工任务的目标、限制和验收条件供人审阅。`plan show` 会并列展示原始请求、强制范围、效果和授权。执行器不会自动把「禁止构建」等自由文本转成拒绝规则。可在 `task create` 或 `plan create` 时指定 `--read-only`，将可选范围限制为精确的只读能力。

1. 查看 `pikanix task show 1` 和 `pikanix task show 2`，再运行 `pikanix plan show "$draft"`。核对每步效果、当前规划者、授权与顺序。暂停、取消、存在手工记录或未决作业时，先处理阻塞项或另存一份删减后的计划。
2. 确认后运行 `pikanix plan run "$draft" --confirm 1@0,2@0=nix.store-space@1`。运行系统路径和固定探针使用「任务编号@交接序号」，系统代际、失败服务、关键服务和磁盘诊断还带「=能力名@版本」。请使用本次预览给出的完整值。确认只表达本次执行意图，不能证明文件来源，也不会批准权限。修改顺序、增删任务、移交或暂停恢复后需重新查看。
3. 执行器逐项核验，成功时直接显示 `Result`。若第一步已有长期允许规则而第二步需要询问，第一步会留下核验记录，随后命令停止。用 `pikanix policy explain 2 nix.store-space --version 1` 查看具体原因。仅当系统允许、策略要求询问且你同意时，才运行 `pikanix policy approve 2 nix.store-space --version 1 --handoff 0`。拒绝规则和系统上限仍然有效。
4. 再次查看并运行原计划。已有受管核验记录的步骤显示 `Already verified`，包括用户已验收的步骤。不会自动重跑、重试未知结果或替用户验收。发生异常时先查看原任务和操作，按[恢复指南](../system/execution.md#授权与恢复)核对回执。
5. 运行中的计划读取启动时的文件内容。编辑文件不会中止当前运行。要暂停某项，用 `plan show` 给出的 `task revoke` 命令。每次派发前都会复查任务，遇到暂停或交接变化时停止后续派发。已提交的效果需要单独核实。各步独立提交，后续失败不会撤销先前的结果。

### 编辑原计划

编辑副本中的 `steps` 数组即可调整顺序或删减步骤。删除步骤不会取消任务，暂停一项也不会改变其他任务。用 `pikanix plan show 文件名` 重新预览，CLI 会校验全稿，再从同一份本地快照读取任务、规则和进度。任务移交后仍可查看原计划。

按 `Check` 提示查看 [`policy explain` 的决策依据](../system/execution.md#长期规则与任务批准)。权限满足后，用预览给出的最新确认值[逐项执行](#逐项执行与接续)。请勿把预览输出直接交给 Shell。手工记录不能代替受管证据。已核验的结果进入人工验收，未决结果按[任务记录](./tasks.md)核对。

## 用两个任务试一遍

在仓库根目录运行。示例在临时状态目录中创建任务，退出子 Shell 后不改变终端原有配置。无需模型、互联网或执行器。未安装 NixOS 策略时看到 `System: blocked or unavailable` 属于预期行为。

```sh
(
  set -eu
  umask 077
  export XDG_STATE_HOME="$(mktemp -d)"
  cargo build --locked
  p=./target/debug/pikanix
  read_id=$("$p" task create --read-only --agent pika --goal 核对运行系统 \
    --scope nixos:current-system --constraint 仅本机 --acceptance 路径已核验)
  space_id=$("$p" task create --read-only --agent pika --goal 查看磁盘空间 \
    --scope nix:store-space --constraint 不清理文件 --acceptance 已报告可用容量)
  draft="$XDG_STATE_HOME/plan.json"
  "$p" agent plan "$read_id" "$space_id" > "$draft"
  "$p" plan show "$draft"
  "$p" task revoke "$space_id" --after 0
  "$p" task handoff "$read_id" --after 0
  "$p" plan export "$read_id" "$space_id" > "$XDG_STATE_HOME/recovered.json"
  "$p" plan show "$draft"
  printf 'Plan saved in %s\n' "$draft"
)
```

第二次查看时，运行系统检查已由用户接手，交接序号为 1。磁盘检查已暂停，可按 `Resume` 提示恢复。两次查看使用同一文件。即使其中一个任务已由用户接手，`plan export` 仍能将这两个步骤导出到 `recovered.json`。若要在示例结束后继续，请把 `XDG_STATE_HOME` 指向示例打印的文件所在目录。

## 复用固定版本的工作流

工作流保存带版本的步骤。用 [`workflow check`](#保存一次常用检查) 接续匹配的只读检查，或用 [`workflow start`](#启动与恢复) 创建一批新任务和独立计划。

### 在临时目录中试用

在仓库根目录运行。示例无需模型、网络服务或执行器，最后停在计划预览。

```sh
(
  set -eu
  umask 077
  export XDG_STATE_HOME="$(mktemp -d)"
  cargo build --locked
  p=./target/debug/pikanix
  "$p" workflow register 系统检查@1 nixos.current-system@1
  "$p" workflow register 系统检查@2 nixos.current-system@1 nix.store-space@1
  "$p" workflow list
  "$p" workflow show 系统检查@2 --compare 系统检查@1
  draft="$XDG_STATE_HOME/check.json"
  "$p" workflow start 系统检查@2 > "$draft"
  "$p" plan show "$draft"
  "$p" task list
  printf 'Plan saved in %s\n' "$draft"
)
```

对比结果中的 `Added: nix.store-space@1` 表示第二版增加了磁盘空间检查。反向对比会显示 `Removed`。如果两个版本保留相同步骤但调换了顺序，会显示 `Order changed`。能力版本或资源改变会列出删除和新增两项。

### 保存一次常用检查

在配置好[系统检查](./diagnostics.md)的终端里，假设第 3 组就是以后想反复查看的一组。先核对原报告，再给这组步骤命名。

```sh
pikanix plan report --check 3
pikanix workflow register 巡检@1 --from-check 3
pikanix workflow show 巡检@1
pikanix workflow check 巡检@1
```

- 注册只写入本人的 `workflows.json`，按原顺序保存能力名、版本和资源。保存的是当时选择的全部步骤，包含没有批准或查询失败的项。工作流不保存任务号、结果、文件路径、服务名单或授权。跨启动跟踪组包含独立的变更关系，不能用它注册。
- `workflow check` 只接受全部步骤都只读的明确修订版，沿用 `plan check --reuse` 的交互。它查找最近一组能力、版本和顺序完全相同的未完成普通检查，哪怕原组由手工选择或其他修订版创建。先展示原始记录和待办范围，回车保留原状。确认接续时沿用原任务和原有归属，跳过已核验步骤，也不会补采其他组的观测。
- 没有匹配时，先审阅范围，输入 `yes` 才新建本地手工任务。每项任务标注工作流修订号。创建前会重新检查定义和检查组历史。逐项核验系统许可和个人规则，长期规则已经允许的项可立即执行。关键服务的实际名单由当前运行系统指定。审核建组不会复制原组的批准。
- 若工作流不可用或已删除，可用 `pikanix plan resume 3` 直接接续原组。需要刷新结果时，用 `plan check` 显式选择能力并新建一组。包含构建探针的工作流仍须通过 `workflow start` 生成独立计划。

### 注册与升级

- `系统检查@2` 的 2 是工作流修订号。`nix.store-space@1` 的 1 是独立的能力版本。名称区分大小写，最多 48 个字符，以字母或汉字开头，可含数字和连字符。修订号为无前导零的正整数。所有命令都按完整标识查找。查看列表或尝试打开不存在的修订版、从不存在的检查组注册时，都不会创建状态目录。
- 用 `pikanix capability list` 查看本机 CLI 支持的能力。可选当前系统路径、固定探针、[三项常规诊断](./diagnostics.md)和[关键服务状态](./diagnostics.md#检查指定的关键服务)，每项最多出现一次，按注册顺序组成一至六步。用户服务重启须另行批准，不能注册为工作流。不支持任意命令、嵌套工作流、定时触发或自动选择最新版。
- 相同定义可以重复注册。同一修订号下改变步骤、顺序或版本会被拒绝。要升级或调整顺序，注册新修订版，再用 `workflow show 新标识 --compare 旧标识` 核对效果。仍可选择旧版启动。注册不会改变现有任务、用户策略、系统能力或第三方公开目录。
- `Available` 只说明当前 CLI 能解析所有固定依赖。用 `pikanix status --all --ping` 查看手工任务对应的系统许可、个人规则和执行器响应。具体任务仍需各自核对授权。注册时拒绝未知依赖。升级或回退后，已保存的能力名、版本或资源若无法精确匹配，受影响的修订版标为 `Disabled`。`workflow show` 会列出依赖，`workflow start` 会在创建任何任务前停止。可以恢复兼容实现，或另建修订版。其他可用工作流仍能启动。

### 启动与恢复

1. 在日常使用的账号和状态目录执行 `pikanix workflow start 系统检查@2`，将标准输出保存到一个**新文件**。每步默认创建手工任务。要让 Pika 负责这批新任务的规划，在启动时加 `--agent pika`。两种方式都不调用模型或执行检查。可加 `--session ID` 关联已打开的会话，关闭会话后任务保留。
2. 用 `pikanix plan show 文件名` 查看计划。每项任务目标都标出工作流修订号、原步骤位置和能力版本。审批按当前任务和基线独立处理。用户的长期规则仍会参与决策，上次的单次批准不会复制。按[计划审阅步骤](#逐项执行与接续)确认顺序和交接序号后再执行。
3. 计划输出丢失时，用 `pikanix task list` 查找原任务，再按[导出步骤](#确认建任务)恢复计划。工作流目录不可用时仍可导出。再次运行 `workflow start` 会新建任务。
4. 执行中断时按[逐项执行与接续](#逐项执行与接续)核对原计划与回执。编辑本次计划不会改写工作流，发布新修订版也不会改变已创建的任务。

### 保存和回退

工作流目录使用独立的 `workflows.json`，与[任务文件](./tasks.md)同处 `$XDG_STATE_HOME/pikanix/`，默认在 `~/.local/state/pikanix/`。目录和文件仅限当前用户。格式版本 1 保存所有者 UID、工作流标识以及有序的能力名、版本和资源。它不保存规划者、会话、任务编号、批准、回执或凭据。

注册沿用私有目录锁和原子替换。启动在一次加锁期间读取完整定义、校验依赖和会话，并一次写入所有任务。不要在运行时手工修改文件。同一账号能直接修改本地文件，修订号不能证明来源。格式未知、所有者不符或目录记录损坏时停止读写工作流，保留原件。恢复前先备份当前文件，并核对备份所属账号与定义。普通任务和已有计划可独立使用。

回退时保留工作流文件，旧 CLI 只能接续其支持的计划和任务记录。新增能力的回退限制见[兼容与回退指南](./diagnostics.md#兼容与回退)，引入版本见[版本与兼容](../reference/compat.md)。恢复新版后可再次查看工作流。工作流定义无需迁移或重新执行历史操作。

## 从一句话开始

仅在已准备[本地模型和隔离环境](#可选的本地模型排序)时使用这个入口。每次调用都要用 `--local-model` 指定本机已有的 GGUF 文件。缺少这个参数时 `agent ask` 会失败，不会尝试短语匹配、下载模型或转向远程服务。

没有模型时，用 `pikanix plan check --preview` 查看默认检查的范围和权限，或用 `pikanix capability list` 浏览其他操作。两者都不创建任务。选定操作后可以直接[创建任务](#确认建任务)。

```sh
printf '%s\n' '请查看当前运行的系统和可用磁盘空间。' |
  pikanix agent ask --local-model /path/to/model.gguf
```

Pika 可以建议四种只读检查，分别是运行系统路径 `nixos.current-system@1`、系统代际 `nixos.system-generations@1`、失败的系统服务 `systemd.failed-services@1` 和磁盘空间 `nix.store-space@1`。模型可选择零至四项并排列顺序。程序拒绝重复和越界编号。构建探针与重启均不在候选范围内。

指令从标准输入读取，限一行、最多 1024 字节，不会写入任务。请勿输入凭据。模型可能误解语义或漏掉约束，请逐项核对能力版本、资源、效果和验收条件。空建议、错误或不符合预期时可直接结束。`agent ask` 不创建任务、不授权、不执行检查。

纯只读建议会列出固定版本的 `plan check --reuse` 命令。亲自检查时，核对后运行它，可[接续匹配的检查](./diagnostics.md#采纳只读建议)，没有匹配时先确认是否新建。想交给 Pika 规划新任务时，选择 `plan create --read-only --agent pika`。只需选一种。

## 可选的本地模型排序

假设本机已有两个交给 Pika 的独立任务，任务 1 检查当前系统，任务 2 检查磁盘空间。可以让模型根据一条指令建议先后顺序。这个模式只能排列已有步骤，不能增删任务或改变授权。

先确认当前 NixOS 代际的 `/run/current-system/sw/bin` 提供下列工具。

- `llama-completion` 来自 [llama.cpp](https://github.com/ggml-org/llama.cpp/blob/master/tools/completion/README.md)，须支持离线补全、提示文件和 GBNF 语法约束。当前适配器使用单线程 CPU。选择可信来源、适合本机内存且支持直接文本补全的 GGUF。
- `bwrap` 须支持用户命名空间、`--ro-bind-fd` 和 `--ro-bind-data`。本地 `nix-store` 须能查询推理程序的 Store 依赖。项目不会自动安装这些工具。

把下例的文件路径换成本机已有的普通 GGUF 文件的绝对路径。请使用新文件名保存结果，避免覆盖原计划。

```sh
(
  set -eu
  umask 077
  draft=$(mktemp)
  printf '%s\n' '先检查磁盘空间，再查看运行中的系统。' |
    pikanix agent plan 1 2 --local-model /path/to/model.gguf > "$draft"
  pikanix plan show "$draft"
)
```

- **一次选择。** 模型排序仅接受 2 至 16 个未暂停、未结束且归 Pika 的任务，范围须对应[四种只读检查](#从一句话开始)。指令从标准输入读取，限一行、最多 1024 字节。交互终端可以直接输入。不要粘贴凭据、隐私日志或其他未批准内容。模型路径、指令和选择都不保存为后续调用的默认值。
- **输入范围。** 模型只接收本次指令、临时位置编号，以及注册表中的能力名、版本和公开说明。不会自动提供任务编号、目标、约束、回执、批准记录或会话。能力相同的步骤可以在指令中按输入位置区分。
- **本地隔离。** CLI 用当前系统的 `nix-store` 查询推理程序闭包。随后通过 bubblewrap 建立独立网络和文件视图，只读挂载运行依赖、选定模型和内存中的提示文件。没有用户主目录、宿主套接字或继承的凭据环境。不会将提示放在进程参数中。运行环境不满足时停止。
- **结果校验。** 模型只能返回位置数组，例如 `[2,1]`。本地逐项检查数量、唯一性和范围，再复核所选任务是否变化。推理期间发生移交、撤销或进度变化时丢弃结果。输出仍是原来的计划格式，批准和执行继续使用现有命令。
- **失败与回退。** 依赖查询限 10 秒，推理限 120 秒，模型标准输出限 1024 字节。缺依赖、模型无效、超时或输出异常时命令失败，不调用远程服务，不自动切换模型。可用 `pikanix agent plan 1 2` 保持原顺序，也可用 `pikanix plan export 1 2` 手工导出。

维护者可在已准备上述工具的 NixOS 上运行 `python3 tests/llama_smoke.py ./target/debug/pikanix`。脚本在临时目录生成微型未训练 GGUF，预期固定返回 `[2,1]`，验证建议和排序两种调用，核对任务文件逐字节不变。这个检查验证调用链和协议，不能评估自然语言排序的准确性。

## 计划文件与兼容性

计划格式独立编号为 `schema: 1`。文件只保存所有者 UID 和各步的任务编号、能力名、版本、资源。任务编号仅在原状态目录中有意义，请在原账号和原状态目录使用。UID 与编号不能证明文件来源。不要把文件交给其他客户端或模型，除非已经允许披露其中的任务引用。

每份草稿包含 1 至 128 个不同任务，文件上限为 64 KiB。只读取普通文件，拒绝符号链接、未知字段、重复键、版本不符、越界资源和不存在的任务。手工更改能力或资源不能扩大任务范围。输入损坏时保留原稿，重新生成或修复副本。

原本依赖 `plan create` 或 `workflow start` 自动分配给 Pika 的脚本需显式加 `--agent pika`。仅限 Pika 的规则不适用于新建的手工任务。已有任务保留原归属，旧记录缺少规划者时按手工任务处理。原先用 `agent ask` 做短语匹配的脚本，若操作已知，可直接指定能力与版本。需要模型建议时再选择本地模型。

旧版 CLI 只能查看其支持的计划和任务记录。回退前请保留原计划并核对[兼容与回退指南](./diagnostics.md#兼容与回退)。重新打开计划不会重做历史操作。设计边界见[架构 v0.8](../design/architecture.md)。
