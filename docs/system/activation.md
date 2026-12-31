# 临时激活与单独回退

[文档索引](../README.md)

要验证一个新系统，先[记录基线](./changes.md)，再由本机管理员核对真实构建并批准一次切换。**`test` 会立刻改变运行系统，能重启服务、执行特权脚本、修改文件和应用数据。** 请先在可丢弃的 NixOS 虚拟机中练习，保留可启动的旧系统与独立的数据备份。

临时切换调用候选的 `switch-to-configuration test`。要更改默认启动项，请先阅读[持久启动与回退](./boot.md)并单独配置权限。临时激活不请求切换启动项或系统配置档，不修改配置仓库。自定义激活脚本有 root 权限，管理员需审阅来源、锁定输入和脚本。Store 路径对比无法预测脚本的全部副作用。

## 配置与授权

在可信的主机配置中导入 [PikaNix 模块](../../nix/module.nix)。以下示例让 UID 1000 能在自己的终端核验系统和失败服务，并允许**管理员**为这个 UID 建立主机变更记录。

```nix
{
  services.pikanix = {
    enable = true;
    activationOwners = [ 1000 ];
    generationReaders = [ 1000 ];
    serviceReaders = [ 1000 ];
    ttlSeconds = 120;
  };
  nix.settings = {
    sandbox = true;
    sandbox-fallback = false;
  };
}
```

- 默认名单为空。构建要求本机 Nix 严格沙箱和本地构建。管理员负责信任的二进制缓存、锁定依赖及下载策略。构建可能使用网络和磁盘。
- 只有实际 UID 和有效 UID 都为 root 的本地进程能使用 `activation`。用户执行器没有激活接口。模块不配置 sudo、setuid、Nix trusted-users 或 Agent 权限。
- 主机任务由管理员建立。UID、任务编号、操作名和交接序号用于区分主机操作，可与用户任务对照。主机日志独立存放，不读取或跟随用户可写的任务文件。**在用户任务中取消或移交，不能撤销管理员另行建立的请求。** 管理员应先撤销请求，再按新序号准备。用户授权、计划、候选 JSON 和任务编号都不能单独批准激活。
- 旧系统和候选都应保留模块、恢复所需的名单和可用的管理员入口。候选关闭入口时，需走 NixOS 自身的恢复路径。

## 构建和预览

由管理员在已有的、经过审阅的主机 flake 中增加一个包输出。假设 `self` 和 `pikanix` 在 outputs 的参数中，`workstation` 是实际主机名。

```nix
packages.x86_64-linux.pikanix-candidate =
  pikanix.lib.candidate self.nixosConfigurations.workstation.config.system.build.toplevel;
```

在这份可信 flake 的根目录，以管理员身份执行下列两步。第一步把配方描述固定到 root 私有目录。第二步检查派生的精确输出并构建或复用该系统。

```sh
nix build --no-write-lock-file --out-link /var/lib/pikanix-activation/candidate .#pikanix-candidate
pikanix activation build --owner 1000
```

用返回的完整输出路径代替下文的 `NEW_SYSTEM`。普通用户先导出闭包并完成 [plan track](./changes.md)。请保留输出的检查组号。基线读取和激活分别授权。

```sh
nix path-info --recursive --json NEW_SYSTEM > candidate.json
pikanix plan track candidate.json
```

如果主机启用了[构建时发布声明](./changes.md#从本机系统产物读取声明)，普通用户也可以用 `pikanix plan preview --from-store OLD_SYSTEM NEW_SYSTEM` 对比两个实际产物，再用 `pikanix plan track --from-store NEW_SYSTEM` 代替上述导出和跟踪步骤。将两个参数替换为完整的 NixOS Store 路径。完成基线中的代际检查后，可以用 `pikanix plan preview --change 1 --from-store` 按实际基线组号再次核对同一对产物。清单不会改变管理员入口的候选选择或授权。

## 先看影响，再决定是否申请

已有固定构建后，管理员选择主机任务编号和新的逻辑操作名。以下以任务 17 为例。先只做预览。

```sh
pikanix activation prepare --owner 1000 --task 17 --action trial --handoff 0 --preview
```

- 四个 `prepare` 入口都支持 `--preview`。程序按原规则检查主机策略、运行系统、候选、已有变更和交接序号，读取实际 Store 闭包。预览不会保存请求、生成可批准的实例、启动审批计时、升级日志或创建 GC 根。预览期间会短暂锁定主机日志，避免并发提交干扰核对。
- 默认每侧最多列出八个变化路径。加 `--all` 查看完整差异。若两个系统都[发布了声明](./changes.md#从本机系统产物读取声明)，还可加 `--declarations` 查看软件、服务、启动配置、声明的提交号和锁文件摘要。两份声明从这次闭包对比使用的确切系统产物中读取。它们无法证明实际构建输入、应用可用性或启动结果。
- 显式要求的声明缺失或格式错误时命令失败。去掉 `--declarations` 可单独检查实际闭包。`prepare` 系列只在预览时接受此选项。已保存的请求可用 `pikanix activation review INSTANCE --declarations` 核对，读取失败时原请求仍在。

## 审批一次切换

移除 `--preview` 和 `--declarations` 后再次准备，会重新检查全部输入并**写入待批准的主机请求**。预览不固定系统状态，请审阅这次新生成的结果。

```sh
pikanix activation prepare --owner 1000 --task 17 --action trial --handoff 0
pikanix activation show
pikanix activation review INSTANCE
```

检查运行基线、候选、系统配置档、代际、启动标识、有效期和闭包差异。`prepare` 默认每侧列出前八项，`--all` 或 `review` 显示全部。使用报告中本次生成的 `INSTANCE`。在有效期内明确执行其中一种操作。

若在查看完整差异时超过审批窗口，`review` 返回非零且不会再提示执行激活命令。撤销原请求，重新准备并核对变更。已派发的操作要按[中断处理流程](#回退或核对中断)核查。

| 决定 | 管理员命令 |
| --- | --- |
| 取消或清理过期请求 | `pikanix activation revoke INSTANCE` |
| 批准并立即切换 | `pikanix activation test INSTANCE --candidate NEW_SYSTEM` |

每台主机同时只保留一个待决定或待核实的操作。等待批准时释放文件锁，提交时会重新读取策略、固定配方、构建结果和基线。实例过期、输入漂移或已撤销时拒绝执行。持久化派发意图后若最后一次检查拒绝，只有原进程能在启动程序前登记撤销。发现外部手工变更时，核对现状并重新审阅。请勿并发运行其他管理员切换工具，它们不使用这把锁。

成功退出且运行系统与候选一致后，普通用户运行 `pikanix plan verify --live GROUP` 查看运行路径和失败服务。重启后使用 `pikanix plan verify GROUP` 分别核对实际启动、当前运行、配置档和服务。服务未出现在失败列表中仍需按业务要求验收。

## 查找回退目标

管理员可以先运行 `pikanix activation recovery`。它在主机日志锁内核对当前系统、策略、保留的构建和实际闭包。它不会启动审批计时、创建请求、改写记录、建立 GC 根、切换系统或重启。历史记录用 `pikanix activation show --all` 单独查看。

- **运行时回退**选取最近一次未撤销操作中的临时试用。若最近一次未撤销操作已是回退或启动变更，不会再向前找一次旧试用。
- **启动回退**单独查找最近一次未撤销的启动变更。后续临时试用不会遮住它。已恢复的启动变更不会再次成为目标。
- 各项显示原操作、原回执阶段、曾记录的回退目标和本次检查结果。预检通过时给出采用最新交接序号的 `--preview` 命令和未使用的操作名，可复制命令展开差异。若两项都要恢复，**先恢复运行系统，再运行 `pikanix activation recovery` 重新核对启动目标**。先执行启动回退会让原试用失去受管的运行时回退入口。若日志只剩一格，两个请求只能保存一个，过期或撤销都不会退还名额。保留原生 NixOS 恢复路径。
- 只要有待批准或待核实操作，命令会停止，先用 `pikanix activation show` 检查。单个回退目标失效时继续检查独立范围，但整条命令返回非零。原记录有未核实效果时会保留提示，管理员确认接手也不能补造退出结果。若本次选中的记录本身是一次效果未核实的回退，命令会标出实例并返回非零，仍展示另一范围的可用入口。不要重放原回退。

查到目标只代表这次检查的情况。**新增请求和真正回退仍需分别操作**，配置源和应用数据要另行恢复。程序只查受管记录，不枚举全部原生代际。

## 回退或核对中断

若要恢复最近一次试用的运行基线，先核实应用数据与旧程序兼容，再单独准备。以下 `INSTANCE` 指原试用实例，`RESTORE_INSTANCE` 和 `OLD_SYSTEM` 来自新的报告。

可先执行 `pikanix activation prepare-rollback INSTANCE --action restore --preview` 查看恢复范围和反向差异。保留的恢复目标来自原操作的运行基线。确认要申请时再执行以下命令。

```sh
pikanix activation prepare-rollback INSTANCE --action restore
pikanix activation rollback RESTORE_INSTANCE --candidate OLD_SYSTEM
```

回退同样会运行特权脚本。它不能恢复配置源和应用数据。在同次启动已完成切换核验时，用 `pikanix plan verify --recovery GROUP` 复查。跨启动使用普通 `verify`。

| 看到的记录 | 处理办法 |
| --- | --- |
| `Pending` | 检查尚未派发的请求，可撤销。 |
| `Dispatched` 或 `Exit unknown` | 禁止重放。先查原作业和服务，再用 `pikanix activation reconcile INSTANCE` 记录当前运行系统。缺失退出码时必须在另一次启动后才能解除阻塞。 |
| `Failed` 或运行路径不符 | 检查部分生效的脚本、配置和数据，修复后重新核对。成功退出但路径未知时，可用 `reconcile` 补充运行路径。 |
| 已核查仍有未证实的效果 | 管理员可用 `pikanix activation acknowledge INSTANCE --running EXACT_SYSTEM` 明确接受残余风险。必须与最近观测和当前路径一致。原退出状态保留。当前启动必须已有对应观测。 |

`pikanix activation show --all` 查看独立的主机历史。私有目录 `/var/lib/pikanix-activation` 中的 `journal.json` 在首次保存启动变更或按更新的交接序号准备回退时从格式 1 升至[格式 2](./boot.md#日志与兼容)。两者都保留首次和最近一次实际观测及其启动标识，记录上限 1024 条。最后一条只用于准备回退，撤销该回退也会耗尽容量，请预留原生 NixOS 救援路径。未知格式、容量不足或不一致时停止提交。每个输出的 `result-*` 和每次试用或启动变更的 `previous-*` 是保留构建和回退基线的 GC 根，后续构建不会替换旧基线。当前没有自动清理或日志轮换。移除根可能导致无法恢复。升级或降级前停止变更、保留完整目录、固定输出和可用程序，在支持对应格式的版本中核对。不要删除记录来绕过去重。

## 隔离验证

`nix build .#activation-test.driver --no-link` 构建来宾和驱动并检查脚本。支持 KVM 和 nixos-test 的构建机可用 `nix build .#activation-test --no-link -L` 运行[独立测试](../../nix/activation-test.nix)。来宾使用 NixOS specialisation 派生测试候选，在来宾中实际构建、临时切换、单独回退、模拟丢失回执并重启。普通 `nix flake check` 不启动来宾。
