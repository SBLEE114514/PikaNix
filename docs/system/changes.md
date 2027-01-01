# 预览与跟踪 NixOS 变更

[文档索引](../README.md)

**只看差异**可以用 `plan preview` 对比原系统与候选，或用 [`plan diff`](#核对保存的观测) 回看两次检查。**需要跨重启接续**时，用 `plan track` 保存基线，变更后用 `plan verify` 核验。中断后再次运行核验命令即可接续。跟踪和核验会保存本地记录，不会激活、重启、回退或修复服务。

## 变更前预览和变更后对比

按手上的材料选择一种预览方式。只有配置时，先[对比声明](#在构建前查看配置声明)。系统已构建时，可[直接读取已发布的声明](#从本机系统产物读取声明)，或[导出闭包清单](#构建后查看闭包)。需要跨重启核验时，在实际变更前[保存基线](#变更前)。

### 在构建前查看配置声明

可以把下面的输出放进可信的主机 flake 的 `outputs` 属性集。假设输入名为 `pikanix`，已绑定 `self`，请将 `HOST` 换成配置名。两个版本应使用相同的导出函数。

```nix
previews.HOST = pikanix.lib.preview self.nixosConfigurations.HOST.config;
```

假设基线与候选分别在两个已经锁定依赖的本地目录里，导出到目录外。

```sh
exports=$(mktemp -d) &&
  nix eval --no-write-lock-file --json ./baseline#previews.HOST > "$exports/base-config.json" &&
  nix eval --no-write-lock-file --json ./candidate#previews.HOST > "$exports/new-config.json" &&
  pikanix plan preview --config "$exports/base-config.json" "$exports/new-config.json"
```

前两条 Nix 命令会求值，请先审查配置及其输入。最后一步只读本地文件，可加 `--all` 展开。比较范围包括 `environment.systemPackages` 中的包、启用且未被排除的系统服务单元及其 `wantedBy`、`requiredBy` 关系、内核、initrd 和引导器类型。单元路径改变时需自行审查服务定义。清单不导出服务脚本，也不覆盖所有软件自带单元和用户服务。清单里的名称与路径可能敏感。

声明差异不能证明运行状态或下一次启动目标。两份文件均未经认证，不授予执行权限。`plan diff --candidate` 接受下文的闭包清单。

### 从本机系统产物读取声明

管理员可将精简声明随主机系统一起构建。这样在排查重启前后的变化时，只需检查组号，不必寻找两份旧的导出文件。**默认关闭。** 开启后，软件清单、服务名称与依赖、内核和启动设置会出现在可公开读取的 Nix Store 中，还可能随主机产物进入二进制缓存。清单不包含工作树、脚本内容、凭据或锁文件原文。

下面是主机 flake 的 `nixosSystem.modules` 列表里的一项。假设 `self` 指向主机 flake，已经提交 `flake.lock`，并另行导入了 PikaNix 模块。

```nix
{
  system.configurationRevision = self.rev or null;
  services.pikanix = {
    enable = true;
    declarations.enable = true;
    declarations.lockSha256 = builtins.hashFile "sha256" (self.outPath + "/flake.lock");
  };
}
```

若已设置 `system.configurationRevision`，保留原来的声明。锁文件摘要可省略。只记录 40 或 64 位小写十六进制提交号，缺失或其他格式显示为未知。这里的提交号和摘要来自构建时的配置。要复查来源，还要独立核对主机仓库、锁文件和实际构建参数。工作树有未提交修改、输入曾被覆盖或构建使用了不同参数时，不能用一个提交号或锁摘要断定构建可复现。

确认两个系统构建时都启用了清单，再执行下面的预览。在可信目录中用 `readlink` 取得完整系统路径，`./result` 指向已经构建的候选系统。

```sh
before=$(readlink -e /run/current-system) &&
  after=$(readlink -e ./result) &&
  pikanix plan preview --from-store "$before" "$after"
```

只读每个系统目录下的 `pikanix-declarations.json`，上限 32 MiB。系统目录和文件都必须由 root 持有、无写权限。只接受符合 `nixos-system-*` 命名要求的完整 Store 路径，拒绝链接和 `.drv` 文件。普通派生也可以采用这种名称。`preview` 和 `track` 不会证明发布者身份或系统能否启动。需要信任本机 Store 和提供该产物的配置。命令没有重新构建、校验签名或检查当前仓库。若任一产物已被回收、没有发布清单或清单损坏，命令停止，仍可单独查看历史观测或使用已有导出。

确认预览后，可在交互终端用 `pikanix plan track --from-store "$after"` [记录基线](#变更前)。跟踪不会复制清单或固定 GC 根。

### 构建后查看闭包

已有构建好的 NixOS 候选系统时，可以在激活前比较两份闭包。下面假设 `./result` 指向候选系统。在可信目录中运行，先用 [Nix path-info](https://nix.dev/manual/nix/latest/command-ref/new-cli/nix3-path-info) 将两份清单保存在新临时目录，再交给 PikaNix 离线预览。

```sh
exports=$(mktemp -d) &&
  nix path-info --recursive --json /run/current-system > "$exports/current.json" &&
  nix path-info --recursive --json ./result > "$exports/candidate.json" &&
  pikanix plan preview "$exports/current.json" "$exports/candidate.json"
```

默认各列出最大的五个新增和移除的 Store 路径。加 `--all` 展开全部。路径按完整标识比较，同名重构建可能同时出现在两侧。NAR 字节数表示序列化大小，不能用来预测磁盘释放量。

预览只读两个普通文件，不调用 Nix、不建任务、不激活系统。文件可能包含敏感的软件清单，请保存在本机。支持 Nix 2.28.3 验证过的对象格式，每份最多 32 MiB、65,536 个路径，需要一个可到达全部依赖的 NixOS 系统根。缺少引用、存在多个根、同一路径的大小、哈希或依赖不一致时停止。清单来源未经核验，不能证明当前系统、服务行为和下次启动目标，也不能作为授权凭据。

### 解释为什么包含某个输出

已有导出时，可以用 `pikanix plan why` 查看一条从系统根到指定 Store 路径的最短引用链。沿用[构建后查看闭包](#构建后查看闭包)保存的 `$exports` 目录，把目标换成实际路径。

```sh
pikanix plan why "$exports/candidate.json" /nix/store/0123456789abcdfghijklmnpqrsvwxyz-ripgrep-14.1.1
```

输出先标明这是未核实的导出，再给出引用边数和从根到目标的完整路径，每个节点独占一行，下一行被上一行引用。链中的边只表示“在这个导出里，A 引用了 B”，不代表程序实际运行的关系，也不能证明谁安装了它或哪个模块引入它。等长链不唯一时，从根开始按广度优先遍历，每个节点的 `references` 先按完整 Store 路径升序，先发现的节点决定前驱；因此打乱 JSON 的键或 `references` 数组顺序不会改变结果。根引用自身、图中有环或链很长时仍会终止；查询根本身只显示一个节点。

目标必须是导出中的完整 Store 路径。短名、子路径或同名不同哈希不会被猜测，命令返回非零并保持标准输出为空。目标不在该导出中时也只说明它不在该导出里，不能推断是否已安装、可回收空间或由哪个配置引入。缺引用、重复的条目路径或已解析字段（`narSize`、`narHash`、`references`）、多个根、非法系统输出或截断的导出会在打印任何路径前停止，错误写到标准错误。额外元数据（例如 `registrationTime`、`signatures` 或未来新增字段）按映射忽略，不参与引用边、大小、哈希或一致性判断；当前不检查这类字段内的重复键，也不使用其值。

若想从当前终端实际命中的 `rg` 出发，可以把 Store 路径换成 `--program`：

```sh
pikanix plan why "$exports/candidate.json" --program rg
```

程序模式复用 [`pikanix env which`](../guide/environments.md) 的只读定位逻辑：只读取本进程的 `PATH` 和文件元数据，在第一个命中的位置停止，不运行程序、不调用 Shell 或 `which`，也不改选后面的同名文件。输出先单列本次本机观测，依次是首个命中路径、解析后的真实路径和所属 Store 条目；随后才是与精确路径模式相同的未核实导出证据。引用链的目标取解析后路径的第一层 Store 条目，不直接使用解析前命中的路径或可执行文件子路径。定位把搜索时观察到的文件身份、解析出的真实路径和该目标的执行权限绑定在同一次观测中；首个命中在解析期间被替换或解析目标失去执行权限时，程序保留未知并以非零退出。该检查只覆盖命令返回前，返回后路径仍可能变化。

首个命中位于 Store 外、位于 `/nix/store` 内但不是可识别的 Store 条目、在定位期间被替换或失去执行权限、程序名不合法、缺少 `PATH`、没有命中或搜索顺序无法判定时，命令以非零状态退出，标准输出为空，不打印本机段落或引用链，也不会越过首个命中改选导出中的同名软件。查询失败不会写入状态或任务。

`--program` 读取的是当前进程的 `PATH`，导出可能来自另一台机器或不同时间；两段证据分开列出，不能据此推断另一台机器上的命中。导出中的链仍只表示“A 引用了 B”，不表示本机 `PATH` 依次经过这些路径，最短链也可能不唯一。验证真实系统关系时，请按[构建后查看闭包](#构建后查看闭包)用 `nix path-info` 从实际系统导出；手写的测试闭包只用于检查命令行为，不代表实机系统关系。

两种模式都不调用 Nix、不执行目标程序、不激活系统，也不创建任务或保存状态。精确路径模式只读本地导出文件；程序模式另读当前进程的 `PATH` 和文件元数据。导出文件可能包含敏感的软件清单，请保存在本机；导出可能来自另一台机器或不同时间，路径比较只对这份文件成立。

### 核对保存的观测

变更前运行 `pikanix plan check` 留下第一组观测。自行变更并重启后，运行新的 `pikanix plan check`，再用 `pikanix plan diff --last` 对比最近两组。若中间还做过其他检查，用 `pikanix plan history` 确认组号，再执行 `pikanix plan diff 1 2`，把示例组号换成实际编号。

若保留了预览时的候选文件，还可以运行 `pikanix plan diff 1 2 --candidate /path/to/candidate.json`。第二组的系统代际记录会分别与候选根路径核对。比如 `Running: match` 和 `Booted: different` 表示采集时运行的系统符合预期，但本次启动使用了另一个系统。启动项记录只提供线索，下次启动仍待核实。路径一致不能证明发生过重启或该文件确实是当时批准的版本。

对比按参数顺序逐项匹配已核验的观测。组号表示创建顺序，组内任务可能在不同时间完成。缺项、旧文字诊断或不完整的失败服务名单会显示未知。服务从失败名单消失不能证明服务已恢复，新出现的失败也不能直接归因于这次变更。可按输出中的 `action show` 回看证据。

## 变更前

使用同一台主机、同一用户和私有状态目录。先按[诊断指南](../guide/diagnostics.md#先配置允许范围)启用系统代际和失败服务两项读取权限。下文沿用所选预览方式的路径和变量。若使用闭包文件，请保留[导出清单](#构建后查看闭包)时的终端和 `$exports` 目录。

核对预览后，在交互终端运行 `pikanix plan track "$exports/candidate.json"`。已有[声明预览](#在构建前查看配置声明)时也可以用 `pikanix plan track --config "$exports/new-config.json"`。若候选系统在构建时[发布了声明](#从本机系统产物读取声明)，可直接用 `pikanix plan track --from-store "$(readlink -e ./result)"`，省略导出步骤。三种方式选一种即可。

如果还需要确定服务有没有悄悄停掉，先在原系统和候选系统[配置关键服务](../guide/diagnostics.md#检查指定的关键服务)，再用 `pikanix plan track --critical "$exports/candidate.json"` 建立基线。`--critical` 也可与 `--config` 一起用。后续核验和复查沿用建组时选择的检查项，按当时运行系统的名单读取。已有两项检查的组不会自动扩展。

确认建组只会在本地保存候选根路径、启动标识和任务。每项读取分别按当前策略授权，结果保留在各自的操作记录里。等各项核验完成后，再单独决定是否变更系统。候选文件未经认证，不提供激活权限。接续时无需保留原文件。

如果基线组号为 1，已核验系统代际，两边的产物都还保留着声明，可以直接用组号复查当时的候选变更。

```sh
pikanix plan preview --change 1 --from-store
```

该命令只读原基线中核实的运行系统和建组时记录的候选，使用两者的本地声明比较软件、服务与启动设置。加 `--all` 展开。即使已经重启或回退，这两个比较对象仍保持不变。基线缺少代际证据、组号指向后续核验、任一声明不可读时，命令停止。若要判断变更的实际结果，请使用下面的核验和历史报告。

## 变更后

若管理员只[更改了默认启动项](./boot.md)，运行系统可能仍是原来的。重启前由管理员用 `pikanix activation boot-status` 核对配置档和引导器默认项。重启后再由原用户核验实际启动结果。

| 当前情况 | 运行 | 将看到什么 |
| --- | --- | --- |
| 重启后登录 | `pikanix plan verify` | 确认采集本次启动的状态，与原基线比较 |
| 临时切换运行系统，尚未重启 | `pikanix plan verify --live` | 在完整基线之外，单独核验同一次启动里的运行状态 |
| 本次核验后另行恢复，仍未重启 | `pikanix plan verify --recovery` | 再采集一次，与原基线和上次核验比较 |
| 中断或再次查看 | `pikanix plan verify` | 只补当前阶段的缺项，完成后复用保存的证据 |

默认选择最近一次 `track`。多次变更时用 `pikanix plan history` 找到基线组，例如 `pikanix plan verify 1`。重启前若还没有开始临时切换核验，普通 `verify` 只接续原基线。每条基线在同一次启动中最多建立一组变更核验和一组恢复复查。

检查组绑定本次启动和第一项受管操作的运行路径。第一项已登记执行意图但丢失回执时，绑定仍然有效。单独批准尚未派发的任务不会锁定整组。

如果中途切换了运行系统，`pikanix policy explain` 会提示该组属于另一个运行系统，已有长期允许规则也一样。`pikanix plan resume` 和 `pikanix plan verify` 在接续该组前会先显示已保存的结果，再核对运行系统。路径不符或无法核对时，命令停止并给出查看组报告的入口，不询问是否接续。普通检查组没有这项绑定。

同一次启动中恢复原系统后，可以重新审阅未开始的项。重启后不能再补写上一次启动的缺项。需要独立的新观测时使用 `pikanix plan check`。

若在核验前或核验中途紧急回退，缺失的变更观测要保留为未知。此时 `--recovery` 会提示单独检查，避免把恢复后的状态填入原组。先运行 `pikanix plan check nixos.system-generations@1 systemd.failed-services@1` 单独采集恢复后的状态。若原基线包含关键服务，在这条检查命令末尾加 `systemd.critical-services@1`。再用 `pikanix plan diff 1 4` 比较原基线和新组。请换成实际组号。

## 接手一项变更

用 `pikanix plan history` 找到原始基线组号。假设基线是第 1 组，运行 `pikanix plan report --change 1`。这条命令读取一次本地历史，不联系执行器、不查询当前启动状态，也不创建任务或目录。可在脚本里运行。`pikanix status` 展示跟踪组时也会给出这条入口。

报告只列出这条基线和明确关联的检查组，按建组顺序展示。同一次启动内的临时切换核验和恢复复查共享同一个 `Boot` 编号。编号只在这份报告内区分保存的启动标识，不能据此推断中途重启了几次。

- 每一组都将实际启动路径、运行路径和系统配置档与保存的候选路径比较。`Failed` 是已观测的失败服务数。核验进度只计算有结构化证据的检查项。哪怕一组全部核验完毕，也可能仍有服务失败。
- 最新关联组会与原基线比较，有上一次核验或复查时也会与它比较。只有基线时，变更效果未知。最近一组缺项时，保留未知，不能用旧结果补齐。恢复复查只反映当时的观测，不能证明回退操作成功。
- 用报告中的 `plan report --check` 和 `action show` 命令查看详情。需要核验本次启动时，另行运行 `pikanix plan verify 1`。该命令可能要求确认新建检查组。

需要查看[系统产物发布的声明](#从本机系统产物读取声明)时，运行 `pikanix plan report --change 1 --from-store`。程序按相应组已核验的运行路径，分别对比基线与最新组、前次与最新组的本机声明，并关联服务变化。此时读取的是本机仍保留的产物。声明不能认证实际构建输入。若还没有后续组、缺少运行路径、已回收产物或无法安全读取和关联声明，命令保留普通历史报告，指出未知部分并以非零状态退出。不会重新执行检查。

## 用脚本回看一次变更

在同一个本地账号中，用基线组号读取变更记录。以下示例需要 Bash 和 jq，列出每次核验的组号、启动序号、所处阶段、运行系统是否符合候选，以及未开始的任务数。

```bash
set -o pipefail
pikanix plan report --change 1 --json |
  jq -e 'select(.kind == "saved_change" and .schema == 1)
    | .observations
    | map({check: .report.check, boot, phase: .report.tracking.phase,
           running: .matches_candidate.running, pending: .report.progress.pending})'
```

命令只读本地记录，不能与 `--from-store` 同用。它不查询执行器或当前主机，也不需要候选产物还在磁盘上。没有基线、指定了后续组号或记录校验失败时，命令不输出报告并返回非零。退出码 0 只表示读取成功。

格式 `saved_change` 版本 1 的 `baseline` 是基线组号。`observations` 按建组顺序列出基线和直接关联的检查组，包含未完成组。只有第一项时还没有后续核验。布尔字段的 `null` 表示未知或不适用。

| 字段 | 含义 |
| --- | --- |
| `boot` | 从 1 开始的报告内启动序号。同一次启动用同一序号，不能跨报告比较。 |
| `report` | 对应组的完整 [`saved_check` 版本 1 摘要](../guide/diagnostics.md#本地脚本读取检查摘要)，包括步骤编号、进度和结果。 |
| `matches_candidate` | 把启动时系统 `booted`、运行系统 `running`、系统配置档 `system_profile`、引导项候选 `boot_entry` 分别与原提议的系统路径比较。 |
| `running_matches_baseline` | 本次运行系统是否与基线一致。基线自身留空。 |
| `running_matches_previous_follow_up` | 与紧邻的上一次后续核验比较。第一次后续核验时留空。缺少观测时不会跳回更早的成功记录。 |
| `failed_services_on_same_system`、`critical_services_on_same_system` | 失败服务、关键服务各自的运行系统是否与本组代际检查一致。只有 `true` 支持把相应结果关联到该系统。 |

受管操作已经核验但只留下旧版文字时，进度仍算 `verified`，结果标为 `legacy_text`。需要结构化观测的比较会留空。文字报告也会单列可用的结构化观测数量。

摘要省略实际启动 ID、路径、服务名、任务原文和回执。组号、任务号和结果仍是本地信息，外传需另行授权。路径匹配不能证明激活或回退成功，也不能预测下次启动或证明应用健康。旧版单组 JSON、任务存储和授权格式保持不变。

## 怎样判断结果

- `Running: match` 和 `Booted: different` 表示运行系统符合候选路径，本次启动使用的系统不同。系统配置档、引导项候选和下次实际启动分别判断。
- `Newly failed: demo.service (exit-code)` 表示服务新出现在失败列表里，括号内是后续查询结果。基线缺失、列表不完整或同组观测来自不同运行系统时，差异标为未知，已核实的失败总数仍会显示。服务移出列表不能证明它已恢复正常。
- `api.service: running -> inactive` 表示这个服务从运行变为未活动，即使两次都没有失败服务也会显示。`outside selection` 表示这一侧的名单不包含该服务。`unknown` 表示纳入名单但证据不足。缺少整项读取权限时对比会标为未知。
- `Running vs baseline: match` 仅说明运行路径与最初记录一致。旧配置档代际可能已被清理。配置源、应用数据和激活回执需分别核对。

可离线运行 `pikanix plan diff 1 2` 展开指定两组的证据，再用输出中的 `action show` 查看详情。核验不读取或重放管理员操作，也不能补发丢失的回执。

### 定位服务变化

两侧本机产物都保留了声明时，可以运行 `pikanix plan diff 1 2 --from-store`。程序只按两个检查组各自**已核验的运行系统路径**打开清单，显示配置提交号和锁文件摘要是否一致。即使两组都只做了系统代际检查，也能对比这两项。不完整的失败列表无法确认新增失败，另行核验的关键服务仍可独立对比。路径矛盾时停止关联。

普通的 `plan diff` 和 `plan verify` 不会自动读取 Store 清单。若系统已被回收，可继续查看保存的观测。原来的任务、授权、存储版本和激活日志保持不变。

保留了变更前后的两份声明导出时，可按实际组号和文件路径运行下面的离线对比。

```sh
pikanix plan diff 1 2 --config base-config.json new-config.json
```

只有两份声明分别匹配对应组采集的运行路径，并且两组失败列表都完整时，才会关联新增失败服务与服务单元、`wantedBy`、`requiredBy` 的变化。若两次还核验了关键服务，程序也会列出两边都在名单中、状态明确且发生变化的服务。例如失败列表都为空，`api.service` 却从运行变为未活动时，可以检查 `wantedBy` 是否变更。导出文件来自用户，关联只提供排查线索。未导出的服务不能据此判断是否安装。

<details>
<summary>记录升级与降级</summary>

普通跟踪至少需要 v7，选择 `--critical` 需要 v9。读取历史不会迁移或重跑任务。

先同步升级 CLI 和执行器。旧版本无法读取当前格式时，请保留新版目录，按[备份和回退指南](../guide/tasks.md#升级备份和回退)在独立副本中核对升级前的状态。不要用旧副本覆盖新增记录。

</details>
