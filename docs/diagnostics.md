# 用 PikaNix 检查系统

在已配置的 NixOS 终端运行 `pikanix plan check`。它会创建三个独立的本地任务，依次检查系统代际、失败的系统服务和磁盘空间。每项先显示影响。默认输入 `yes` 只批准眼前这一个任务，回车跳过。匹配的长期允许规则可以省掉对应询问。拒绝、缺权限或出错时显示未知，继续其他独立检查，最后返回非零退出码。报告中单个字段未知时，查询本身仍可能成功。

只想查磁盘可以直接运行 `pikanix plan check nix.store-space@1`。交互入口要求标准输入输出都是终端，按当前用户的手工任务规则执行，不经过 Agent 和模型。每次调用都会保存新任务，查旧结果请用屏幕上的 `pikanix action show` 命令。只读限制针对受管的系统操作，任务、批准和结果会写入本地记录。

尚未启用执行器时，可以用 `pikanix capability list` 查看能力，或用 `pikanix capability show nix.store-space` 核对效果。自然语言建议需要用户显式选择[本地推理后端](./local-plans.md)，关闭推理时直接选择能力。

### 回看同一组检查

用屏幕列出的实际编号运行 `pikanix plan report 1 2 3`。这会从同一份本地记录读取历史结果，不采集新数据，也不要求执行器在线。没有受管核验结果的任务显示 `Unknown`。旧报告标为 `Legacy`，保留原文。涉及多次操作时按记录顺序列出已核验的结果，任务状态单独展示。

## 先配置允许范围

在[模块配置示例](./managed-execution.md)中按需为每项增加 UID。以下示例仅开放三项诊断。请替换示例 UID，按自己的 NixOS 发布流程部署。在当前用户会话用 `systemctl --user status pikanix-executor.service` 检查执行器。

```nix
services.pikanix = {
  enable = true;
  generationReaders = [ 1000 ];
  serviceReaders = [ 1000 ];
  spaceReaders = [ 1000 ];
};
```

所有新名单默认留空。原有 `readers` 仍只管当前系统路径，`builders` 仍只管固定探针。每项还要经过用户策略、任务范围、交接序号、执行时限和当前系统基线核验。同一 UID 下的程序共享信任边界。

## 怎样读报告

| 能力与任务范围 | 重点看什么 | 遇到未知怎么办 |
| --- | --- | --- |
| `nixos.system-generations@1` · `nixos:system-generations` | 比较本次启动的系统、当前运行系统和系统配置档。若不同，重启前先核对变更。 | 在操作详情中查看三个路径、能读到的代际编号和启动候选。 |
| `systemd.failed-services@1` · `systemd:failed-services` | 统计首次查询时失败的系统服务，列出最多十个可安全识别的单元和 systemd 的 `Result`，例如 `exit-code`、`timeout`。 | 列表与详情间状态可能改变。用 `systemctl --system status 单元名` 在本机继续查。诊断不读完整日志，不保留或展示单元描述。 |
| `nix.store-space@1` · `nix:store-space` | 分别显示 `/` 和 `/nix/store` 所在文件系统的总量、普通用户可用量。可用不足 10% 标记 `low-space=yes`。 | 两个路径可能共用文件系统，不能把容量相加。Store 扫描未完成会显示 `unknown`，检查本身不会清理文件。 |

系统代际检查读取 `/run/booted-system`、`/run/current-system` 和 `/nix/var/nix/profiles/system`。若能读到符合要求的 systemd-boot 条目，优先列出 EFI 一次性选择，缺少一次性变量时再查 `/boot/loader/loader.conf` 的精确默认项。固件选择、实际启动分区和人工覆盖无法由这些证据确定，因此下次实际启动目标仍标为 `unknown`。常见的受限启动分区可能只返回未知。不要为了诊断扩大启动分区的读取权限。

Store 占用按已分配的块数估算，硬链接去重，不跟随符号链接。最多扫描 30 万项、32 层目录，遍历预算最多一秒，在元数据调用之间检查。扫描期间的并发写入、压缩和共享物理块都会影响估算。可回收量另列为 `reclaimable=unknown`，本版不分析 GC 根，也不做垃圾回收。

## 脚本与计划

以下命令批量保存三个手工管理的任务，生成计划并预览，不会执行检查。只有显式添加 `--agent pika` 才会按 Pika 归属匹配规则。请保留新文件及其中的任务编号。

```sh
draft=$(mktemp)
pikanix plan create --read-only nixos.system-generations@1 systemd.failed-services@1 nix.store-space@1 > "$draft"
pikanix plan show "$draft"
```

按[计划指南](./local-plans.md)逐项核对并按需批准，使用预览给出的完整 `--confirm` 值运行。新增诊断的确认项包含能力和版本，例如 `1@0=nixos.system-generations@1`。普通 `plan run` 遇阻即停，接续时跳过已核验步骤。新结果随命令输出，原始证据保留在操作记录中。

`plan create --read-only` 和 `task create --read-only` 只接受已注册的精确只读范围，包含构建或重启会在创建任务前整批拒绝。任务范围保存后不可扩展，执行器对照范围再次拒绝写操作，长期允许规则也不能越界。自由文本目标和限制供人核对。工作流可固定三项诊断。可选本地模型的建议范围包括这三项和当前系统路径核对。[第三方提案](./external-proposals.md)默认仅接受当前系统路径核对。

## 单独批准重启

首版修复针对**预先指定的单个用户服务**。系统服务失败列表仅供诊断，不能从中选择全机服务重启。普通用户的 systemd 管理器负责执行，模块不增加 sudo 或 Nix 可信用户。服务自身可能联动其他单元、中断进行中的工作或改变应用数据，操作无法自动撤销。

管理员按需在同一配置中同时设置 `restartUsers = [ 1000 ];` 和 `restartUnit = "demo.service";`。示例假定目标是已存在的普通用户服务。不能选择执行器自身、别名、模板占位符或通配符。首先核对任务、目标单元和影响。

```sh
id=$(pikanix task create --goal '重启 demo.service' --scope systemd:restart-user-service \
  --constraint '只处理自己的 demo.service' --acceptance '服务活动且实例已更新')
pikanix policy explain "$id" systemd.restart-user-service --version 1
```

确认服务名和交接序号后才执行下一组命令。重启拒绝长期自动允许，保留长期禁止。它不能进入计划、工作流或外部提案。批准绑定任务、交接、运行系统和单元名。

```sh
pikanix policy approve "$id" systemd.restart-user-service --version 1 --handoff 0 --unit demo.service
pikanix capability run "$id" repair systemd.restart-user-service --version 1 --handoff 0
pikanix action show "$id" repair
```

执行前检查规范名称、加载状态、活动状态和实例编号。已停止或过渡中的服务会被拒绝。原先在运行的服务用 `try-restart`，已失败的服务用 `restart` 尝试恢复，二者均使用 `--job-mode=fail` 避免替换冲突作业。预检、派发和复核之间仍可能发生外部变化。成功时保存前后状态和 `InvocationID`，要求服务活动且实例更新。重复相同编号只读取既有结果，同一任务不能安排第二次重启。

**中断时不要重试。** 先看 `pikanix task show "$id"` 和原服务状态。若记录已登记意图但未核验，确认原请求已结束或无法继续后按提示交接，再用新的交接序号和原单元名重新批准。核对仍需要用户执行器在线。原系统基线或单元已变更时，批准会被拒绝，请保留待核实记录并人工检查。对原编号运行 `capability reconcile` 只查当前状态。即使服务活动，也会记录 `Unknown` 回执、保留 `NeedsReview` 并返回非零，不能自动认定重启成功或完成验收。核对后可取消该记录。取消不会恢复外部效果。

## 兼容与回退

本版沿用任务格式 v1 至 v5、计划格式 1、工作流格式 1 和执行协议 2。模块策略仍为 1，新字段只在启用对应能力时出现。CLI、模块和执行器应一起升级。旧任务和原两项能力的确认参数保持有效。

从 `0.1.0-dev.11` 起，诊断与重启观测写入[独立版本的结构化字段](./task-progress.md#升级备份和回退)。旧客户端会拒绝含未知字段或能力的记录。回退前停止派发，保存完整状态目录和计划，先在副本中验证旧客户端能否读取。含新记录的目录请保留给兼容版本，避免删字段或覆盖未完成任务。恢复兼容版本后按原编号核对，不能用旧快照重放服务操作。
