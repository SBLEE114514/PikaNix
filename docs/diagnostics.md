# 用 PikaNix 检查系统

在已配置的 NixOS 终端运行 `pikanix plan check`。它会创建三个独立的本地任务，依次检查系统代际、失败的系统服务和磁盘空间。每项先显示影响。默认输入 `yes` 只批准眼前这一个任务，回车跳过。匹配的长期允许规则可以省掉对应询问。拒绝、缺权限或出错时显示未知，继续其他独立检查，最后返回非零退出码。报告中单个字段未知时，查询本身仍可能成功。

只想查磁盘可以直接运行 `pikanix plan check nix.store-space@1`。检查和接续要求标准输入输出都是终端，按当前用户的手工任务规则执行，不经过 Agent 和模型。只读限制针对受管的系统操作，检查组、任务、批准和结果会写入本地记录。

尚未启用执行器时，可以用 `pikanix capability list` 查看能力，或用 `pikanix capability show nix.store-space` 核对效果。自然语言建议需要用户显式选择[本地推理后端](./local-plans.md)，关闭推理时直接选择能力。

### 怎样读检查结果

普通检查和接续结束时，`Saved findings` 汇总同组已保存的结果。也可以用 `pikanix status` 回看最近一组，或运行 `pikanix plan report --check GROUP` 展开指定组的每项结果和证据。下面是一组示例。

```text
Saved findings for check #1 (observations may be from different times)
  Booted matches running, profile differs from running, candidate unknown. Next boot unverified.
  Failed system services: 3 at first observation (2 unlisted)
  Space available: / below 10%, /nix/store at least 10%
```

- 这次启动的系统与查询时的运行系统相同，系统配置档不同。启动候选未知，不能据此确定下次启动结果。
- 初次查询发现 3 个失败的系统服务，只有 1 个保存了名称。展开报告可核对当时取得的详情。服务可能已改变状态。
- 根文件系统可用空间不足 10%。阈值按每个文件系统单独判断，不能把两个容量相加，也不能据此推断能回收多少。

只汇总所选范围。关键服务按 systemd 状态计数，应用健康需要单独证据。缺失的查询或只有旧文字的诊断会标为未知，旧记录仍能展开。组内结果可能来自不同时间，若已核验的运行路径不同会单独提醒。接续后仍保留先前核验的结果。需要刷新时重新运行 `pikanix plan check`。

### 先看能做什么

用 `pikanix plan check --preview` 查看默认检查会创建的任务、读取范围和当前许可。单独预览一项可用 `pikanix plan check --preview nix.store-space@1`。加 `--reuse` 时按相同的能力、版本和顺序查找最近的未完成普通检查组。找到后显示原任务进度，只为待执行的手工步骤列出当前许可。跟踪变更的检查组独立保存。

预览无需交互终端，不创建目录或任务，不联系执行器。`NixOS` 表示系统许可，`Manual` 是手工操作的长期偏好。`unknown` 表示无法核实。实际运行前仍会重新选择和核对任务，逐项检查授权。预览不会锁定审批或执行资格。

运行 `pikanix status` 回看最近一组检查，找出尚未完成的任务，并核对执行器套接字。首次查看不会创建状态目录。查看 `plan history`、任务、会话、工作流和规则列表也不会初始化状态。首次使用 `plan check --reuse` 或 `plan track`，在确认保存前退出不会留下目录。若确认期间另一个终端已创建状态目录，先重新查看历史，再决定是否继续。这些行为只针对 CLI 本身。启用执行器的用户服务后，systemd 可能已为它创建状态目录。读取已有记录会照常校验，遇到损坏或只剩备份的任务记录时停止。`status`、`plan history`、`plan check --reuse` 和 `plan track` 在初次读取时若遇到写锁会提示稍后重试，普通列表命令会等待写入结束。历史进度只说明当时记录了什么。上一次启动漏掉的观测无法补采，跨重启时用原基线组号 `pikanix plan verify GROUP` 进行新的核验。

- `pikanix status --all` 按能力列出已注册版本、当前 NixOS 对本用户的许可、手工操作采用的长期规则和相应模块选项。表中 `ask`、`allow`、`deny` 只反映手工任务。要核对某项任务的归属、批准和基线，使用 `pikanix policy explain TASK NAME --version VERSION`。
- `pikanix status --ping` 主动向同一用户的本机执行器发送一次固定探测，不传任务、规则或文件内容。执行器忙、版本不匹配或没有响应时返回非零。执行器停止后套接字可能仍在，默认命令仅检查文件类型和所有者。排查时可运行 `systemctl --user status pikanix-executor.service`。
- 同一条命令可加 `--all --ping`。收到响应也要在派发时核对任务库、授权和系统基线。未安装模块时仍可查看本地记录，系统权限显示未知。

普通检查中如果有未开始的步骤被系统许可或手工规则明确拒绝，`status` 会给出第一项的 `policy explain` 命令。仍有可以审阅的步骤时可继续原组。若剩余步骤全部被拒，且没有待核实或暂停的操作，会保留原组查看入口，按当前许可另列可审阅的范围。查看提示不会新建或替换任务，原来的 `pending` 数量保持不变。

当没有待接续的检查时，提示按当前权限选择 `plan check --reuse` 的具体范围。只允许查看当前系统路径时会单列该检查。关键服务、重启和构建不会自动加入。试用工具会显示单独的入口，已有开放任务时优先提示原编号。执行 `env try` 将保存新任务，`env resume` 沿用原任务。两者在已获许可时都可能直接运行示例。

### 回看同一组检查

| 目的 | 命令 |
| --- | --- |
| 按创建顺序从新到旧列出检查组 | `pikanix plan history` |
| 查看最近一组结果，包括未完成的检查 | `pikanix plan report --last` |
| 接续最近一组未完成的检查 | `pikanix plan resume` |
| 指定检查组，例如第 2 组 | `pikanix plan report --check 2` 或 `pikanix plan resume 2` |
| 查找与当前选择完全匹配的未完成检查 | `pikanix plan check --reuse` |
| 离线比较最近创建的两组，含未完成的组 | `pikanix plan diff --last` |
| 指定两组并按给定顺序比较 | `pikanix plan diff 1 2` |
| 只比较两个任务中的同类已核验操作 | `pikanix action compare 1 4`，参数为任务号，详见[操作记录](./task-progress.md) |
| 重新采集当前状态，创建新组 | `pikanix plan check` |

例如，在核验系统代际后关闭了终端。用原账号和状态目录运行 `pikanix plan resume`，先看已保存的结果和剩余范围。输入 `yes` 确认继续，回车退出。接续仍逐项核验当前权限与基线，需要批准时另行询问。已核验的结果来自历史，可能与本次新采集的结果时间不同。

只有尚未开始、仍由用户手工管理的任务可以继续。暂停、交给 Agent、已有手工操作或结果未决的任务不会自动执行。其他独立检查可以继续。若最近一组只有阻塞项，命令会提示核对，不会自动改跑更早的一组。已取消和已结束的任务不会重新打开。

历史和报告无需执行器。旧任务没有分组时，继续用 `pikanix plan report 1 2 3`，替换为实际任务编号。没有受管核验结果的任务显示 `Unknown`，旧文字报告标为 `Legacy`。用输出中的 `action show` 命令展开原始证据。

常用的普通检查可以[保存为工作流](./workflows.md#保存一次常用检查)。用 `pikanix workflow register 巡检@1 --from-check 3` 保存第 3 组选定的步骤，再用 `pikanix workflow check 巡检@1` 复用。保存步骤不会复制原组的任务、批准或结果。

### 本地脚本读取检查摘要

`pikanix plan report --last --json` 读取最近创建的一组，包括未完成的组。也可用 `--check 2` 指定组号。命令只读本地记录，无需执行器或推理后端。以下示例在已有 jq 的终端中列出尚未核验的任务。

```sh
pikanix plan report --last --json |
  jq -e 'select(.kind == "saved_check" and .schema == 1) |
         [.steps[] | select(.progress != "verified") | {task, capability, progress}]'
```

退出码 0 表示报告读取成功。判断是否有问题要检查各项 `finding`。同组观测可能来自不同时间，已核验的检查也可能发现故障。没有记录、指定组不存在或校验失败时返回非零，不输出报告。脚本应检查命令退出码并拒绝未知版本。一次变更涉及多组时可用 [`plan report --change 1 --json`](./tracked-checks.md#用脚本回看一次变更)。任务号列表和 `--from-store` 不接受 `--json`。

- 格式 `saved_check` 版本 1 独立于存储格式。顶层 `check` 是组号，`tracking` 在普通组为 `null`，跟踪组记录基线组号 `baseline` 和阶段 `phase`（`baseline`、`live`、`after_reboot` 或 `recovery`）。
- `progress` 汇总四种进度。按原顺序排列的 `steps` 含任务号、能力名、版本、进度和结果摘要。`verified` 有受管核验证据，`pending` 是未启动的手工任务，`blocked` 需要核对，`closed_without_verification` 已关闭且缺少核验。进度不授予派发资格。
- `mixed_running_systems` 只比较已核验且符合系统输出格式的运行路径。旧记录中的任意标签不参加比较。少于两条有效路径时为 `null`，出现不同路径时为 `true`。字段中的 `null` 始终表示未知或不适用，不能按零或正常处理。

| `finding.kind` | 可据此判断的内容 |
| --- | --- |
| `unverified`、`legacy_text` | 分别缺乏核验、仅有历史文字。两者都不能推出具体诊断结果。 |
| `running_system` | 当时的运行系统路径已核验。 |
| `boot_targets` | `booted_matches_running`、`profile_matches_running` 分别把启动时系统和配置档与运行系统比较。可见的 `candidate` 给出来源 `efi_one_shot` 或 `loader_default` 以及 `matches_running`，实际下次启动仍待核验。 |
| `failed_services` | 首次观测的失败总数 `total` 及未能逐项列出的数量 `unlisted`。 |
| `critical_services` | `counts` 仅列出观测到的状态及数量，键为 `running`、`exited`、`inactive`、`failed`、`missing`、`masked`、`changing`、`unknown`。应用健康仍需单独检查。 |
| `space` | `root_below_ten_percent` 与 `store_below_ten_percent` 指出对应文件系统的可用空间是否低于 10%。 |

成功时，标准输出的摘要省略单元名、系统路径、启动标识、自由文本和批准记录，仍含本地编号、操作类型与诊断信息。标准错误可能包含本地路径或原始错误字段，脚本应分开处理。输出只供本地读取，分享前需另行审阅和授权。不能把报告交回系统作为计划、授权或完成证明。

### 采纳只读建议

本地模型和第三方提案都可以给出 `pikanix plan check --reuse nix.store-space@1` 这样的命令。直接手工运行也可以。它会选择最近一个能力、版本、顺序完全相同的未完成组。没有匹配时先展示范围，输入 `yes` 才会创建新组。回车退出、遇到暂停或移交都不会另建替代任务。确认期间若其他终端新建了检查组，先用 `plan history` 重新核对。

不带能力参数时，`--reuse` 匹配默认的三项诊断。若希望重新采集所有结果，去掉 `--reuse`。

## 变更前预览和变更后对比

### 在构建前查看配置声明

从 `0.1.0-dev.13` 起，可以把下面的输出放进可信的主机 flake 的 `outputs` 属性集。假设输入名为 `pikanix`，已绑定 `self`，请将 `HOST` 换成配置名。两个版本应使用相同的导出函数。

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

从 `0.1.0-dev.18` 起，管理员可将精简声明随主机系统一起构建。这样在排查重启前后的变化时，只需检查组号，不必寻找两份旧的导出文件。**默认关闭。** 开启后，软件清单、服务名称与依赖、内核和启动设置会出现在可公开读取的 Nix Store 中，还可能随主机产物进入二进制缓存。清单不包含工作树、脚本内容、凭据或锁文件原文。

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

确认预览后可以在交互终端执行 `pikanix plan track --from-store "$after"`。只保留候选路径和原有的跟踪信息，不复制清单、不固定 GC 根。基线中的代际检查通过后，也可以用 `pikanix plan preview --change 1 --from-store` 重新比较原来的运行系统和候选。重启后先 `pikanix plan verify`，再用 `pikanix plan diff 1 2 --from-store`，将组号换成实际编号。详见[跟踪核验](./tracked-checks.md)。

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

### 核对保存的观测

变更前运行 `pikanix plan check` 留下第一组观测。自行变更并重启后，运行新的 `pikanix plan check`，再用 `pikanix plan diff --last` 对比最近两组。若中间还做过其他检查，用 `pikanix plan history` 确认组号，再执行 `pikanix plan diff 1 2`，把示例组号换成实际编号。

若保留了预览时的候选文件，还可以运行 `pikanix plan diff 1 2 --candidate /path/to/candidate.json`。第二组的系统代际记录会分别与候选根路径核对。比如 `Running: match` 和 `Booted: different` 表示采集时运行的系统符合预期，但本次启动使用了另一个系统。启动项记录只提供线索，下次启动仍待核实。路径一致不能证明发生过重启或该文件确实是当时批准的版本。

对比按参数顺序逐项匹配已核验的观测。组号表示创建顺序，组内任务可能在不同时间完成。缺项、旧文字诊断或不完整的失败服务名单会显示未知。服务从失败名单消失不能证明服务已恢复，新出现的失败也不能直接归因于这次变更。可按输出中的 `action show` 回看证据。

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

### 检查指定的关键服务

服务没有随系统启动时，失败列表可能仍为空。要专门核对这些服务，请在上面的 `services.pikanix` 配置块内加入以下选项，将示例名单换成要观察的系统服务。

```nix
criticalServiceReaders = [ 1000 ];
criticalServices = [ "sshd.service" "systemd-journald.service" ];
```

名单默认都为空，启用时两者都要填写。最多提供八个不同的完整 `.service` 名称，不支持通配符或未实例化的模板。`serviceReaders` 只授权读取失败列表。普通的 `plan check`、模型建议和外部提案都不会自动追加关键服务。

在终端运行 `pikanix plan check systemd.critical-services@1`。批准前核对名单。要跨重启比较，用 [`plan track --critical`](./tracked-checks.md)。低层脚本可先运行 `pikanix policy explain TASK systemd.critical-services --version 1`，将 `TASK` 换成实际编号。按需执行它给出的批准命令，其中的 `--baseline` 绑定本次审阅的运行系统。切换系统后需重新审阅。长期 `allow` 适用于该能力在未来代际配置的名单。需要逐次确认名单时保留默认的 `ask`。

每项查询只请求 systemd 的 `Id`、`LoadState`、`ActiveState` 和 `SubState`。不读取日志、配置内容或进程参数，不会启动或修复服务。查询逐项进行，期间服务状态可能改变。

| 观测 | 含义 |
| --- | --- |
| `running`、`exited` | systemd 记录服务正在运行，或主进程已退出但单元仍活动。后者常见于一次性任务。两者都不能证明应用能正常响应。 |
| `inactive`、`failed` | 已加载但未活动，或处于失败状态。是否符合预期取决于服务用途。 |
| `masked`、`missing` | 单元被屏蔽，或 systemd 找不到该单元。 |
| `changing`、`unknown` | 正在切换状态，或缺乏可靠证据。别名、超时、查询失败或无法识别的组合都记为未知。 |
| `outside selection` | 对比时这一侧的名单不包含该服务。无法据此判断是否卸载、停用或恢复。 |

## 怎样读报告

| 能力与任务范围 | 重点看什么 | 遇到未知怎么办 |
| --- | --- | --- |
| `nixos.system-generations@1` · `nixos:system-generations` | 比较本次启动的系统、当前运行系统和系统配置档。若不同，重启前先核对变更。 | 在操作详情中查看三个路径、能读到的代际编号和启动候选。 |
| `systemd.failed-services@1` · `systemd:failed-services` | 统计首次查询时失败的系统服务，列出最多十个可安全识别的单元和 systemd 的 `Result`，例如 `exit-code`、`timeout`。 | 列表与详情间状态可能改变。用 `systemctl --system status 单元名` 在本机继续查。诊断不读完整日志，不保留或展示单元描述。 |
| `systemd.critical-services@1` · `systemd:critical-services` | 逐个查看[指定服务的状态](#检查指定的关键服务)，包括没有出现在失败列表中的服务。 | 核对当前代际的名单和单元全名，必要时单独复查。 |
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

`plan create --read-only` 和 `task create --read-only` 只接受已注册的精确只读范围，包含构建或重启会在创建任务前整批拒绝。任务范围保存后不可扩展，执行器对照范围再次拒绝写操作，长期允许规则也不能越界。自由文本目标和限制供人核对。工作流可固定三项诊断。可选本地模型的建议范围包括这三项和当前系统路径核对。[第三方提案](./external-proposals.md#允许建议只读诊断)默认仅接受当前系统路径核对，审阅诊断建议时需用 `--only` 列出允许的版本。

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

从 `0.1.0-dev.12` 起，新建检查组会将任务文件升级至 v6。升级前请同步更新 CLI、模块和执行器并[备份状态目录](./task-progress.md#升级备份和回退)。旧检查不会自动分组。组内每项任务最多派发一次受管操作；换操作编号不能重新执行，需刷新时用 `plan check`。计划格式 1、工作流格式 1、执行协议 2 和模块策略 1 不变。

从 `0.1.0-dev.11` 起，诊断与重启观测写入[独立版本的结构化字段](./task-progress.md#升级备份和回退)。旧客户端会拒绝含未知字段或能力的记录。回退前停止派发，保存完整状态目录和计划，先在副本中验证旧客户端能否读取。含新记录的目录请保留给兼容版本，避免删字段或覆盖未完成任务。恢复兼容版本后按原编号核对，不能用旧快照重放服务操作。
