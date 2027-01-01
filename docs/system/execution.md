# NixOS 受管执行与恢复

[文档索引](../README.md)

固定操作的名称、版本、范围和模块选项见[能力登记表](../reference/capabilities.md)。本文以当前系统路径和固定构建探针为例，说明授权、执行和接续。默认三项诊断、可选的关键服务检查和单个用户服务重启见[系统诊断与修复](../guide/diagnostics.md)。jq、ripgrep 和 yq-go 的权限、离线示例与持久化选择见[工具试用与声明](../guide/environments.md)。无需模型或 AI 服务。手工任务仍可单独使用，详见[任务进度与恢复](../guide/tasks.md)。

探针只用 Nix 沙箱内的 `/bin/sh` 和内置 `printf` 写入一行固定文本，不需要输入派生或下载。执行器不接收源代码、路径参数、Flake URL、命令或环境变量设置。用户执行器不会构建任意项目、激活系统、切换启动项、回滚或外传任务数据。另有独立的[管理员临时激活入口](./activation.md)，默认关闭。

## 构建与检查

在本分支的仓库根目录运行。当前 Flake 目标为 `x86_64-linux`，需要启用 Nix 的 `nix-command` 和 `flakes`。首次获取锁定的输入、依赖和测试系统可能需要网络。

```sh
nix build .#default --no-link
nix run .# -- capability list
nix flake check
```

`nix flake check` 构建 Rust 包并运行测试，还会检查 CLI、模块配置、固定探针、配置预览和工具声明。它不启动虚拟机，也不会把模块激活到当前主机。仅查看注册表不需要执行器。

## 模块配置

[模块](../../nix/module.nix)默认关闭。以下为测试用 NixOS 配置片段，假定上层 Flake 已把本仓库作为 `pikanix` 输入，并把 `inputs` 传入模块参数。示例中的两个数字是虚拟机用户的 UID。实际配置应核对本地账号，尤其要避免将旧 UID 的许可留给未来复用该 UID 的账号。

```nix
{ inputs, ... }:
{
  imports = [ inputs.pikanix.nixosModules.default ];
  services.pikanix = {
    enable = true;
    readers = [ 1000 1001 ];
    builders = [ 1000 ];
    ttlSeconds = 60;
  };
}
```

- `readers` 和 `builders` 分别控制这两个操作。默认都为空，启用模块只安装 CLI 和拒绝全部调用的策略。指定用户后，其用户级 systemd 管理器会按条件启动 `pikanix-executor.service`。服务不以 root 身份运行，模块不增加 Nix 可信用户和 sudo 规则。
- 试用名单由 `tryJqUsers`、`tryRipgrepUsers` 和 `tryYqGoUsers` 分别控制，默认都为空。只有名单非空时才在策略文件格式 1 中输出对应的 `tryJq`、`tryRipgrep` 或 `tryYqGo` 项；每项包含 `users`、`version`、`output`、`sandbox` 和 `closure`。配置试用会保留固定工具及其运行闭包，并启用用户执行器的私有网络，但不会把工具加入系统 `PATH` 或 `environment.systemPackages`。`tryYqGo` 是新增键，未升级的旧执行器会因未知字段拒绝整个策略文件，因此升级时需同步 CLI、模块和执行器。
- 配置构建用户时需要本机 Nix、严格沙箱、禁用沙箱回退和分布式构建。请保留默认的沙箱 shell。执行器信任管理员维护的 NixOS 配置、Store 和 daemon。模块会检查声明式选项，无法证明管理员未通过其他方式改变运行中的 daemon。
- `ttlSeconds` 为 1 至 120 秒，默认 60 秒。授权只涵盖当前调用。用户身份由本机 Unix 套接字的对端凭据确定，任务编号、操作编号、产物引用和历史执行实例均不授予权限。
- 每位用户的执行器串行处理请求。新请求必须在提交后 5 秒内开始派发，登记时和派发前均检查这一时限。执行时另受授权时限约束。出现 `expired in queue` 表示该请求在登记前已过期。重发前先核对同一操作的状态。
- 服务只接受同一 UID、同一状态目录的调用。CLI 和服务应使用相同的 `XDG_RUNTIME_DIR` 与状态目录。目录必须由当前用户私有。排查连接问题可运行 `systemctl --user status pikanix-executor.service`。连接失败时 CLI 不会自行执行操作。
- 用户可修改自己的状态文件。这里的执行器与 CLI 共享同一 UID 的信任边界，历史记录没有防篡改保证。不要把不可信 Agent 置于同一账号后依赖这些记录隔离它。用户执行器没有远程 Agent 入口、通用 Shell 或特权执行接口。

## 长期规则与任务批准

NixOS 的 UID 名单是权限上限。用户还可以为每项能力设置长期规则。每条规则固定能力名、版本和注册表中唯一对应的资源。加上 `--agent pika` 只匹配规划归属为 Pika Agent 的任务，省略时也匹配手工任务。执行器从任务读取归属，套接字请求不能自报 Agent、确认结果或策略。

- 同一选择条件再次设置会替换原决定。多个条件同时命中时，`deny` 优先于 `ask`，`ask` 优先于 `allow`。无匹配时询问。管理员未允许、策略不可用或规则语义未知时拒绝执行。
- `ask` 需要所有者在本地批准。批准覆盖该任务在当前交接序号和输入基线下对这一能力的调用，通常包括不同操作编号。用户服务重启每个任务只允许一个受管操作，须另行核对单元名。每次仍单独签发短期授权。换代际、换探针时原批准不匹配。移交、暂停、结束任务或更改匹配规则会清除批准。单独关闭会话不影响任务。
- `allow` 省去逐个任务的确认。用户服务重启和[系统程序来源查询](../guide/diagnostics.md#核对系统程序来源)不接受此设置。自动允许仍受任务范围和系统策略约束。修改匹配规则会阻止在途调用继续派发或提交，即使立刻改回原值。请求入队前还会读取任务的策略修订号。等待期间修改匹配规则或新增任务批准，旧请求都不能借用新决定。重复写入相同决定不影响在途调用。
- `policy explain` 只读展示任务范围、本次申请的能力与资源、匹配规则、系统限制和任务批准状态。它不预留执行资格。每个任务只有一个固定资源，跨范围申请会显示 `outside task scope`。确需另一资源时另建任务，单独检查和授权。

例如，若希望自动允许 Pika Agent 核对当前系统，可先运行 `pikanix policy list` 查看现有规则。确认希望替换该选择条件后运行以下命令。

```sh
pikanix policy set nixos.current-system --version 1 --agent pika --decision allow
pikanix policy list
```

用 `pikanix policy remove nixos.current-system --version 1 --agent pika` 移除该条规则，剩余匹配规则仍然有效。需要禁止时用 `--decision deny`。需要暂停单个任务时用 `task revoke`。

## 在启用了模块的隔离系统中操作

下例假定没有匹配的长期规则。先阅读 `policy explain` 的结果，确认需要该能力时再执行 `policy approve`。若已自动允许则跳过批准，若被禁止则停止。用有读取权限的普通用户运行。这里的 `task create` 每次都会创建新任务，已有任务请先用 `task list` 查找原编号。

```sh
read_id=$(pikanix task create --goal "核对当前系统" --scope nixos:current-system \
  --constraint "仅本机" --acceptance "路径与当前系统一致")
pikanix policy explain "$read_id" nixos.current-system --version 1
pikanix policy approve "$read_id" nixos.current-system --version 1 --handoff 0
pikanix capability run "$read_id" read nixos.current-system --version 1 --handoff 0
pikanix artifact show "$read_id" result.read
pikanix task show "$read_id"
```

有构建权限的普通用户可在同一终端继续。示例重复提交相同操作，第二次应显示 `Recorded`。

```sh
build_id=$(pikanix task create --goal "验证本机 Nix 构建" --scope nix:probe \
  --constraint "固定离线探针" --acceptance "派生和内容均通过核验")
pikanix policy explain "$build_id" nix.build-probe --version 1
pikanix policy approve "$build_id" nix.build-probe --version 1 --handoff 0
pikanix capability run "$build_id" probe nix.build-probe --version 1 --handoff 0
pikanix capability run "$build_id" probe nix.build-probe --version 1 --handoff 0
pikanix action show "$build_id" probe
pikanix artifact show "$build_id" result.probe
```

核对结果满足验收条件后，可用 `pikanix task complete "$build_id" --through probe --evidence checked` 结束任务。任务目标、自然语言约束和验收条件供人核对，执行器不会把自由文本解析为额外权限或自动验收规则。

## 授权与恢复

操作编号在同一任务中保持稳定，受管操作编号限 1 至 64 个 ASCII 字符，首字符为字母或数字，后续还可用点、连字符和下划线。登记受管操作时会为它保留 `result.操作编号`。若已有同名手工产物，请先核对原记录，再选择未使用的操作编号。

执行器先核验请求并将操作意图落盘，再按当前用户、任务、操作、版本、资源、执行实例、交接序号、输入基线、时限和策略核对资格。等待 Nix 时释放任务锁。每次启动子进程和提交结果前都重新核对资格。系统策略必须与当前代际中的策略一致。探针基线同时绑定当前系统、派生和预期输出。

| 看到的结果 | 含义与下一步 |
| --- | --- |
| `Verified` | 执行器已记录回执和核验结果。用 `action show` 查看来源和实例。 |
| `Recorded` | 同一逻辑操作已有核验记录。返回历史结果，没有重新执行或重新检查系统现状。确实需要新检查时使用新的操作编号。 |
| `NeedsReview` | 可能仍在执行，也可能回执已丢失。先查服务状态和原作业，不要换编号重发。 |
| `Reconciled` | 交接后只读核对通过。原回执保持 `Unknown`，核验结果为 `Succeeded`，仍是第一次尝试。 |
| 请求被拒或连接中断 | 先用 `task show` 和 `action show` 查持久记录。没有操作意图时检查策略、资源、任务状态和交接序号。已有意图时按下述流程核对。 |

显式交接保留任务和操作编号。不带 `--to` 时由用户手工接管，追加 `--to pika` 时将规划归属设为 Pika Agent。两种操作都不会启动模型或签发授权。假设原探针任务编号为 `$build_id`，操作为 `probe`，当前交接序号为 0，且已确认原执行器无法继续。先运行 `pikanix task handoff "$build_id" --after 0`，使旧实例失去提交资格。若已完成交接，直接使用 `task show` 中的当前序号。序号为 1 时执行以下命令。

```sh
pikanix policy explain "$build_id" nix.build-probe --version 1
pikanix policy approve "$build_id" nix.build-probe --version 1 --handoff 1
pikanix capability reconcile "$build_id" probe nix.build-probe --version 1 --handoff 1
pikanix action show "$build_id" probe
```

核对需要重新授权，过程中不会调用 `nix-store --realise`。交接后 `task show` 会给出对应的 `policy explain` 命令。先看当前结论，只有提示需批准时才运行给出的批准命令。尚未核实的受管操作仍绑定原输入基线。基线变化时不能批准在新基线上核对旧操作，也不能沿用长期允许规则派发。若基线已变、产物缺失或 Store 无法证明来源，保留待核实状态。失败后如仍有执行实例，先检查它，再决定是否继续交接。单独的文件、手工回执或旧授权均不能证明受管操作成功。

- `task revoke TASK --after N` 暂停任务并增加交接序号。`task resume TASK --after N` 需要暂停后的当前序号，恢复时序号再次增加，旧授权不会恢复。不能通过重发旧请求继续工作。
- `task cancel TASK` 封存任务，保留已记录的结果和未决意图。撤销、超时与取消都会阻止后续派发和迟到的成功写入。已交给 Nix daemon 的作业可能继续，系统不会自动撤回它的效果。
- 受管结果引用名为 `result.操作编号`，归任务所有者，保留期元数据设为本次核验授权签发后 24 小时。当前不自动清理，也不创建 Store GC root。元数据可见性不改变 Nix Store 本身的访问规则。
- CLI 与执行器同时升级到协议 2，双方拒绝协议 1，避免旧服务跳过用户确认。系统策略和用户策略各自采用格式 1。遇到未知字段、版本或相互矛盾的记录会停止处理。含 `tryYqGo` 的新系统策略会被未升级的旧执行器拒绝，保存 yq-go 语义还会把任务库升级到 v10；各项能力要求的任务格式、备份和回退步骤见[升级指南](../guide/tasks.md#升级备份和回退)。

### 只确认执行器响应

[状态查询](../guide/diagnostics.md#先看能做什么)默认不连接执行器。显式 `status --ping` 先读取当前用户的本地记录，遇到写锁时提示稍后重试。客户端检查本地套接字所有者，连接时不等待积压队列，双方核对进程 UID。单独的固定消息 `{"ping":1}` 不含授权字段，执行器在打开任务库前返回 `{"pong":1,"protocol":2}`。客户端最多等待一秒读取回包。相同 UID 下也可能存在其他进程，响应只能说明对端理解这条消息，不证明执行器可信、使用相同状态目录或有权执行某个任务。

普通请求和回执仍用协议 2，探测不改变任务格式。旧版执行器忽略不认识的消息，新客户端报告未确认响应，不会重试、降级或改发任务。旧版 CLI 可以继续提交原有格式的请求，存储与能力版本约束仍然有效。

## 虚拟机验收

以下场景已在 `x86_64-linux` 的 KVM 来宾中通过，使用 [Flake 锁定的 NixOS 26.11](../../flake.lock)。执行器测试覆盖两次启动、两位用户、检查组接续、离线对比和单用户服务重启。临时切换与回退使用[另一台隔离来宾](./activation.md#隔离验证)。试用工具和按范围保存声明可单独运行 `nix build .#environment-test --no-link -L`。桌面和远程 Agent 仍属于[架构草案](../design/architecture.md)中的后续目标。

下列命令构建 [NixOS 测试](../../nix/vm-test.nix)所用的系统与驱动，检查 Python 脚本，不启动虚拟机。

```sh
nix build .#vm-test.driver --no-link
```

实际验收另行运行。当前测试派生要求 `x86_64-linux` 构建机提供 `kvm` 和 `nixos-test` 两项系统特性，执行构建的进程需要能访问 `/dev/kvm`。

```sh
nix build .#vm-test --no-link -L
```

若已有成功结果，Nix 可以直接复用缓存。要重新启动来宾验收，可在上条命令中加 `--rebuild`。运行日志中应能看到两次内核启动和各项 `subtest` 的完成记录。测试还会比较重启前后的 `boot_id`。

测试镜像显式包含探针产物，让空 Store 也能导出虚拟机所需的依赖。普通模块仍只依赖探针派生。测试先核对派生和输出路径，再只在来宾的可写层中移除固定产物、保留派生，确认首次构建确实发生。下列服务操作和重启也只发生在来宾中。

| 场景 | 验收条件 |
| --- | --- |
| 停止执行器 | 手工创建和查询任务仍可用。受管调用失败，任务保持 `Created`，重启服务后可继续。 |
| 默认询问与长期规则 | 未批准时没有操作意图。批准不能跨任务或交接复用。通用禁止覆盖 Pika 的自动允许，移除禁止后重新按匹配规则决定。Bob 的允许规则不能突破构建名单。 |
| 两位普通用户 | 两人都能检查当前系统，即使任务编号相同也各自保存状态。Bob 无法读取 Alice 的任务文件、写入她的套接字或通过执行器构建探针。Alice 可构建，产物的来源派生与策略一致。 |
| 会话与归属 | 仅内置 `pika`。关闭会话后可核验原任务，移交后拒绝旧序号。重启保留会话状态和规划归属，重开会话不改变任务的交接序号。Bob 指定 `pika` 也不能取得构建权限。 |
| 请求排队 | 确认请求进入套接字队列后，分别改变并恢复规则、等待超过 5 秒。执行器拒绝过期请求，未登记操作。重新提交的新请求可通过。 |
| Nix daemon 中断 | 原操作进入 `NeedsReview`，重发和手工补写成功回执均失败。产物缺失时只读核对失败，Store 中仍无产物。 |
| 执行期间撤销 | 在 `nix-store --realise` 已启动时分别测试暂停任务和把规则改为禁止再恢复允许。Nix 随后完成构建，旧执行器仍不能写入成功回执或产物引用。 |
| 交接与重启 | 已核验的操作在 daemon 停止时仍可返回 `Recorded`。暂停状态跨重启保留，恢复后旧交接序号失效。新执行者只读核对通过后，原回执仍为 `Unknown`，核验为 `Succeeded`，尝试次数仍为 1。 |
