# 选择下次启动的 NixOS 系统

**这会持久修改系统配置档和 EFI 分区。** 如果只想看差异，使用[离线预览](./diagnostics.md#变更前预览和变更后对比)。只想现在试用，使用[临时激活](./activation.md)。`activation boot` 不请求切换当前运行系统，也不重启。引导器安装脚本有 root 权限，可能产生其他持久效果。

## 使用条件

先在可丢弃的 UEFI 虚拟机中演练。保留能独立启动的旧系统、救援介质和应用数据备份。实际用哪一项启动还取决于固件、菜单选择和设备状态。

1. 本机管理员采用[临时激活的主机配置](./activation.md#配置与授权)，额外明确设置 `services.pikanix.bootOwners = [ 1000 ];`。两份名单默认均为空。启动名单必须属于 `activationOwners`。旧系统和候选都需要保留此 UID 对应的两份策略和支持主机日志 v2 的程序。
2. 当前支持项目锁定版本的 NixOS、UEFI、systemd-boot 和一块挂载在 `/boot` 的可写 FAT EFI 系统分区。固件要能报告所选项和同一分区的标识。只支持 NixOS 生成的、按内容命名的 Type #1 条目。启用 XBOOTLDR、启动计数、限制保留代数、BitLocker 重启、额外条目或文件、设备树或额外 initrd 时请使用 NixOS 原生流程。
3. 有固件下次启动覆盖、引导器一次性或持久覆盖、无法检查的旧条目或歧义参数时停止。内核参数中若含引号、反斜杠、控制字符或额外的 `init=`，或含初始化程序路径在内超过 8192 字节，当前版本拒绝持久变更。工具不会把整行参数放进日志。引导器指纹覆盖分区标识、`loader.conf`、所有条目名和内容。内核与 initrd 只检查路径、存在性和权限，未验证镜像内容或签名。管理员还需审查 `extraInstallCommands` 等自定义特权脚本。
4. 由管理员[固定配方并构建候选](./activation.md#构建和预览)，用户用 `pikanix plan track candidate.json` 保存变更前的检查组。请保留候选系统完整 Store 路径和组号。管理员应独立审阅配置源、锁定输入、特权脚本和数据兼容性。用户检查、任务编号和计划确认都不能批准主机变更。

预检会拒绝遗留的 `/boot/loader/loader.tmp`，并在 512 个条目的检查上限内为候选和回退的特化配置预留位置。请另行检查 EFI 分区的可用容量。

## 审阅并更新默认项

本节的 `activation` 命令都由本机管理员执行。先检查本次实际启动、当前运行、系统配置档、固件所选项和引导器默认项。首次准备要求启动系统、配置档与默认项一致，当前运行系统可为原系统或已经临时试用的候选。

先预览，不保存请求或占用日志名额。

```sh
pikanix activation prepare-boot --owner 1000 --task 17 --action persist --handoff 0 --preview
```

`Store comparison base` 是当前系统配置档，即使运行系统已临时切换到候选，也会保留持久变更前后的实际差异。若两个系统都发布了声明，可按[预览指南](./activation.md#先看影响再决定是否申请)加 `--declarations`。加 `--all` 展开全部变化。准备好审阅实际请求后再执行以下命令。

```sh
pikanix activation boot-status
pikanix activation prepare-boot --owner 1000 --task 17 --action persist --handoff 0
pikanix activation review INSTANCE
```

将 `INSTANCE` 换成本次报告的实例号。对比的是原配置档和候选的实际闭包，即使已临时切换到候选，也会保留原配置档作为启动回退基线。检查目标、有效期和完整差异。在此期间避免并行使用其他 NixOS 管理工具。要取消或清理过期审批，运行 `pikanix activation revoke INSTANCE`。

决定批准时，把 `NEW_SYSTEM` 换成报告中候选的完整路径。**只执行一次**。

```sh
pikanix activation boot INSTANCE --candidate NEW_SYSTEM
pikanix activation boot-status
```

程序先记录意图，用 `nix-env` 登记系统代次。再次核对代次、基线、策略、固定产物、引导器指纹和时限后，单独记录派发意图，再调用候选的 `switch-to-configuration boot`。两步之间可能中断。临时试用的批准不适用于这两步。

成功退出后，还要看报告是否确认配置档和引导器默认项都指向候选。此刻 `Selected entry` 仍是本次启动所选项，`Configured default` 才是已写入的默认项。管理员单独决定是否、何时重启。重启后管理员再次查看 `boot-status`，普通用户用原检查组运行 `pikanix plan verify GROUP`，分别核对实际启动、当前运行、配置档和新增失败服务。[核验指南](./tracked-checks.md)说明了怎样判断缺项。关键业务需要单独验收。

## 单独批准恢复

只允许恢复最近一次未撤销的启动变更，且其结果必须已核实、仍与现场一致。之后的临时试用不会取代这条启动记录。主机有待决定或待核实的操作时，先处理该操作。任务交接后，回退使用日志中最新的交接序号和新的审批实例。用原 `INSTANCE` 准备，核对新的 `RESTORE_INSTANCE` 和旧配置档路径 `OLD_SYSTEM`，再决定是否批准。

先运行 `pikanix activation prepare-boot-rollback INSTANCE --action restore --preview` 可查看将恢复到哪个系统、哪些 Store 路径变化。预览同样要求目标和原操作的记录匹配。核对无误后，重新申请并单独批准。

```sh
pikanix activation prepare-boot-rollback INSTANCE --action restore
pikanix activation review RESTORE_INSTANCE
pikanix activation boot-rollback RESTORE_INSTANCE --candidate OLD_SYSTEM
pikanix activation boot-status
```

这会重新登记旧系统，代次号或引导项名称可能变化。当前运行系统保持原样。重启后用原组号再次执行 `plan verify GROUP`，关注与最初基线的比较。配置仓库、应用数据和曾运行的脚本需另行核对。新系统无法启动时，从旧代次或救援介质接手。

## 中断后接手

先运行 `pikanix activation show --all`，检查原作业和磁盘。确认现场后运行 `pikanix activation reconcile INSTANCE` 补记观测。**不要重复提交，也不要在目标不明时直接重启。**

| 记录 | 含义 |
| --- | --- |
| `Pending` | 未派发，可撤销。 |
| `SettingProfile` | 配置档命令退出状态未知，未派发引导器命令。 |
| `ProfileFailed` 或 `ProfileOnly` | 配置档命令失败或已成功但后续核对未通过。引导器命令未派发，检查配置档是否已变化。 |
| `Dispatched` | 已确认配置档代次，引导器命令退出状态未知。 |
| `Failed` | 引导器命令失败，EFI 分区可能已部分改变。 |
| `Succeeded` 仍提示阻塞 | 退出码已知，至少一项效果未核实。检查运行系统、配置档、默认项及实际启动标识。 |

未解决的记录会阻止新变更。若引导项不完整或不一致，先用原生 NixOS 工具人工核查、修复并重新观测。缺少退出状态时，须先确保存在可靠启动路径，在另一次启动后重新 `reconcile`。管理员确认风险后才能按最新观测解锁。

```sh
pikanix activation acknowledge INSTANCE --running RUNNING_SYSTEM --profile PROFILE_SYSTEM --entry DEFAULT_ENTRY
```

分别填写当前运行路径、系统配置档路径和 `Configured default` 的完整文件名。现场状态与最新观测必须一致。确认不会补造退出码或证明服务健康，也不会发起下一次操作。

## 日志与兼容

从 `0.1.0-dev.16` 起，首次保存启动请求或在原操作交接后按新序号准备回退时，主机日志使用 v2。已有 v1 的 `journal.json` 会先按原字节备份为同目录的 `journal.v1.json.bak`。只读检查不升级，普通试用可继续使用 v1。若在备份后中断，下一次写入会核对原件再完成升级。冲突或未知格式停止写入。用户任务格式不随主机日志升级。

旧版无法读取 v2。升级、降级前暂停主机操作，完整保留 `/var/lib/pikanix-activation`、相关 GC 根、当前系统和支持新版日志的工具。在隔离副本核查旧记录。用旧日志覆盖新日志可能导致重复派发。主机历史最多 1024 条，最后一条仅供回退审批，撤销或审批过期也会占用名额。容量耗尽时保留历史，用原生救援路径处理。

## 隔离验证

在支持 KVM 和 `nixos-test` 的构建机运行 `nix build .#boot-test --no-link -L`。[独立测试](../nix/boot-test.nix)使用真实虚拟 EFI 分区、systemd-boot 和持久来宾磁盘，覆盖审批失效、启动、回退和丢失回执。构建测试盘也需要 KVM。普通 `nix flake check` 不启动来宾。
