# 能力登记表

[文档索引](../README.md) · [实现状态](../status.md) · [版本与兼容](./compat.md)

**本页是 PikaNix 能力的唯一登记表。** 其他页面只说明某项能力怎么用，不再另列清单。新增、删除或改变能力时，先改本页，再改对应的操作指南。

每项能力有固定的名称与版本（`能力名@版本`）和一个精确的任务范围（`--scope`）。创建任务时选定范围的唯一匹配能力；执行器在提交时按任务范围、用户策略、交接序号、输入基线、时限和当前运行系统重新核验。注册或列出能力不授予执行权，同一 UID 下的程序共享信任边界。

模块选项写在 `services.pikanix` 下。所有 UID 名单默认留空；启用模块只安装 CLI 和拒绝全部调用的策略。

## 十一项受管能力

### 只读系统检查

| 能力与版本 | 任务范围 | 效果 | 限制与未知 | 模块选项 | 用法 |
| --- | --- | --- | --- | --- | --- |
| `nixos.current-system@1` | `nixos:current-system` | 读取并复核 `/run/current-system` 指向的 NixOS Store 路径。 | 只反映当前运行系统。不能推断配置源、下次启动目标或服务健康。 | `readers` | [受管执行](../system/execution.md) |
| `nixos.program-origin@1` | `nixos:program-origin` | 核对管理员指定的 1–8 个程序在运行系统 `sw/bin` 下指向的 Store 输出，以及同一系统发布的包清单是否直接列出该路径。 | 只接受手工任务和逐任务批准，工作台仅预览。不运行程序。未发布或无法核实清单时归属为 `unknown`。不能确定安装者、源码或构建输入。 | `programOriginReaders` + `originPrograms` | [程序来源](../guide/diagnostics.md#核对系统程序来源) |
| `nixos.system-generations@1` | `nixos:system-generations` | 比较本次启动的系统（`/run/booted-system`）、运行系统（`/run/current-system`）与系统配置档（`/nix/var/nix/profiles/system`）；能读到符合要求的 systemd-boot 条目时，优先列出 EFI 一次性选择，再查 `loader.conf` 的精确默认项。 | 固件选择、实际启动分区和人工覆盖无法由这些证据确定，下次实际启动仍标 `unknown`。EFI 分区通常不允许普通用户读取，此时 `candidate` 与 `boot_entry` 为 `null`，系统配置档不能代替引导项。 | `generationReaders` | [系统检查](../guide/diagnostics.md) |
| `systemd.failed-services@1` | `systemd:failed-services` | 统计首次查询时失败的系统服务，列出最多十个可安全识别的单元的 `Result`、`NRestarts` 和 `ExecMainExitTimestamp`（Unix 秒）。 | 不读日志、配置内容或进程参数，不保留单元描述。缺失值为 `unknown`。状态已变化时只报变化，不沿用新实例的次数或时间。 | `serviceReaders` | [系统检查](../guide/diagnostics.md) |
| `systemd.critical-services@1` | `systemd:critical-services` | 逐个查询管理员指定的、最多八个完整 `.service` 单元的状态，包括没有出现在失败列表中的服务。 | 每项只读 `Id`、`LoadState`、`ActiveState`、`SubState`，不含日志、配置内容和进程参数。不证明应用能正常响应。不支持通配符或未实例化模板。不进默认检查、模型建议和外部提案，须用 `plan check systemd.critical-services@1` 显式选择。 | `criticalServiceReaders` + `criticalServices` | [关键服务](../guide/diagnostics.md#检查指定的关键服务) |
| `nix.store-space@1` | `nix:store-space` | 分别显示 `/` 和 `/nix/store` 所在文件系统的总量与普通用户可用量，不足 10% 标 `low-space=yes`。估计 Store 占用。对 `/nix/var/nix/gcroots` 下能完整核实的持久根按 Store 目标去重计数。 | 两处容量可能重叠。占用扫描限 30 万项、32 层、一秒，硬链接去重，不跟随符号链接。根计数两轮各限 4096 项、16 层，合计最多 250 毫秒。无法安全核实时显示 `gc_roots=unknown`。不运行 GC，始终保留 `reclaimable=unknown`。 | `spaceReaders` | [系统检查](../guide/diagnostics.md) |

默认检查组 `pikanix plan check` 只包含 `nixos.system-generations@1`、`systemd.failed-services@1` 和 `nix.store-space@1` 三项，按此顺序执行。

### 本地构建

| 能力与版本 | 任务范围 | 效果 | 限制与未知 | 模块选项 | 用法 |
| --- | --- | --- | --- | --- | --- |
| `nix.build-probe@1` | `nix:probe` | 通过本机 Nix daemon 实现模块固定的[探针派生](../../nix/probe.nix)，核对派生的输出、Store 有效性、产物对应的派生及文件完整内容。已有有效产物时 Nix 可直接复用。 | 只构建内置探针，只用沙箱内的 `/bin/sh` 和内置 `printf`。执行器不接收源代码、路径参数、Flake URL、命令或环境变量设置。用户项目不在其范围内。 | `builders` | [受管执行](../system/execution.md) |

### 工具试用

| 能力与版本 | 任务范围 | 效果 | 限制与未知 | 模块选项 | 用法 |
| --- | --- | --- | --- | --- | --- |
| `nix.try-jq@1` | `nix:try-jq` | 用固定的 jq 过滤内置 JSON 示例，预期得到 `pika`。 | 只运行固定的程序、参数和输入。沙箱只读挂载工具依赖，不挂载项目或家目录，不连接外部网络；沙箱无法建立时停止，不退回普通命令。 | `tryJqUsers` | [工具试用](../guide/environments.md) |
| `nix.try-ripgrep@1` | `nix:try-ripgrep` | 用固定的 ripgrep 在内置文本中查找，预期得到 `2:ready: pika`。 | 同上。试用操作都不进入默认检查、模型建议或外部提案。 | `tryRipgrepUsers` | [工具试用](../guide/environments.md) |
| `nix.try-yq-go@1` | `nix:try-yq-go` | 用固定的 yq-go 从内置 YAML 读取 `.service.port`，预期得到 `8080`。 | 沿用离线沙箱。名单独立，默认不启用。二进制名为 `yq`，试用工具名为 `yq-go`。不进入默认检查、模型建议或外部提案。 | `tryYqGoUsers` | [工具试用](../guide/environments.md) |

### 受控修复

| 能力与版本 | 任务范围 | 效果 | 限制与未知 | 模块选项 | 用法 |
| --- | --- | --- | --- | --- | --- |
| `systemd.restart-user-service@1` | `systemd:restart-user-service` | 重启一个预先指定的**用户**服务并核对结果。原先在运行的服务用 `try-restart`，已失败的服务用 `restart`，两者都带 `--job-mode=fail`；成功时保存前后状态和 `InvocationID`，要求服务活动且实例已更新。 | 拒绝长期自动允许，也不能进入计划、工作流或外部提案，每次须单独批准并绑定任务、交接序号、运行系统和单元名。同一任务不能安排第二次重启。系统服务失败列表只供诊断，不能从中选择全机服务重启。 | `restartUsers` + `restartUnit` | [单独批准重启](../guide/diagnostics.md#单独批准重启) |

## 管理员入口不属于用户能力

下列入口由本机管理员直接使用，不经过用户任务和能力授权，因此不在上表登记。它们默认关闭，构建默认开启时会触发模块断言。

| 入口 | 作用 | 模块选项 | 用法 |
| --- | --- | --- | --- |
| 临时激活与运行时回退 | 构建固定候选、临时切换运行系统、单独批准回退或核对中断，写独立的主机日志。 | `activationOwners` | [临时激活](../system/activation.md) |
| 启动项变更与恢复 | 在受支持的 UEFI + systemd-boot 主机上持久修改或恢复默认启动项，不重启。 | `bootOwners`（须属于 `activationOwners`） | [启动项](../system/boot.md) |
| 系统产物声明 | 随主机系统发布精简的包、服务与启动声明，供离线对比。 | `declarations.enable`、`declarations.lockSha256` | [变更跟踪](../system/changes.md#从本机系统产物读取声明) |

`pikanix activation` 和 `pikanix activation boot` 系列只接受实际 UID 和有效 UID 都为 root 的本地进程。用户执行器没有激活、启动或特权执行接口，模块也不配置 sudo、setuid 或 Nix `trusted-users`。

## 逐项授权仍然适用

上表只说明每项能力做什么、边界在哪。实际调用还要同时满足以下条件，任一项不满足都会拒绝或转为询问：

1. 模块 UID 名单允许该用户使用这项能力。
2. 任务的精确范围匹配这项能力，且任务未被暂停、取消或移交给其他执行实例。
3. 用户策略与任务批准允许本次调用；`deny` 优先于 `ask`，`ask` 优先于 `allow`，无匹配时询问。
4. 交接序号、输入基线和运行系统与批准时一致。
5. 请求在授权时限内，且执行器与 CLI 使用相同的账号、状态目录和协议版本。

需要核对某次调用为什么被允许或拒绝时，用 `pikanix policy explain TASK 能力名 --version 版本`。它只读展示匹配规则，不预留执行资格。

## 维护本页

改动能力名、版本、范围、效果或模块选项时，同一提交内更新本页和相关详细页。`pikanix capability list` 与 `nix flake check` 是代码侧的事实来源；本页与它们不一致时以代码为准并修正本页。版本次序和回退限制见[版本与兼容](./compat.md)。
