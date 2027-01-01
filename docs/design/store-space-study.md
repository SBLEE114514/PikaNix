# 可回收空间证据与成本研究

2027-01-01 · **研究结论：暂缓新增候选列举能力，保留 `reclaimable=unknown`** · [文档索引](../README.md) · [P17 任务书](../superpowers/plans/2027-01-01-store-space-study.md)

## 结论摘要

本次研究分开回答三个问题，避免把“闭包差集”“NAR 总字节”“Store 分配块估算”和“实际可释放字节”当成同一件事。

| 问题 | 现有证据 | 结论 |
| --- | --- | --- |
| 能否只读列举候选 | 审核者提供的隔离来宾实测（Nix 2.35.6 / OverlayFS）：固定查询 `nix-store --gc --print-dead` 以 alice 和 nobody 均退出 0（约 0.2–0.4 s、7.4–7.6 KB），但查询本身移除了悬空的自动 GC 根链接，`/nix/var/nix/gcroots/auto` 条目 3→2；静置两秒对照中链接仍在 | **暂缓，不接入只读诊断**。查询伴随可观察的持久元数据变化，不满足“无持久副作用”的只读前提；且只覆盖一个 Nix 版本、一个文件系统和一组夹具。 |
| 能否给出可靠的逻辑大小 | 现有 [`nix.store-space@1`](../../src/nixos/space.rs) 的扫描只给受 30 万项、32 层、最多一秒预算约束的“Store 分配块估算”；闭包导出给的 NAR 字节是序列化长度，不是已分配块；候选数只描述夹具 | 不能给出可回收逻辑大小。下一轮最多考虑独立、显式选择的候选统计，仍标明为估算。 |
| 能否推导实际释放字节 | 其他有效根、跨存活与候选集合的硬链接或共享物理块、并发变化和文件系统共享都未计入；没有运行释放测试，运行器也未取得 Nix 自报的 would-be-freed 字节 | **不能**。不把 NAR 总量、候选数、输出字节或部分扫描当作可回收字节，继续显示 `reclaimable=unknown`。 |

### 证据来源与本轮边界

本文把三类信息分开标注：

- **审核者提供的隔离来宾实测**：由独立审核者在具备 nix 与 `/dev/kvm` 的一次性 NixOS 来宾中运行（锁定 Nixpkgs、KVM、来宾与外网隔离），汇总在本地审核产物 `target/p13-p17-audit.ETxjcjfD/handoff/study-results.json`、`handoff/probes/study-control.diff` 和 `handoff/README.md` 的“P17 的实测边界”段。**审核者提供，本轮未在宿主/来宾复测。** 文中凡引用均标明“审核者提供”。
- **本轮独立复测（宿主机可执行部分）**：两项 Rust 库测试、离线闭包反例、失败反例、硬链接演示、补丁 03 核对、附录代码的语法抽取检查、文档检查与 `git diff --check`。本轮宿主机为 Debian GNU/Linux 13，无 `nix`、无 `/dev/kvm`；未运行来宾，也未在宿主机执行从文档提取的来宾脚本或查询本机 GC 根。
- **仍未验证**：其他 Nix 版本、文件系统或策略；权限拒绝、超时、截断的真实来宾运行；实际释放字节；构建日志隐私；以及查询移除悬空自动根链接的内部原因。逐项见“验证状态”。

审核者提供的四个来宾样本全部 `ok`，并未实测到权限拒绝、超时或截断；不能因为四个样本成功就宣称这些失败路径已在真实来宾中验证。候选数 114/113 只描述该夹具，不是一般结论，也不代表释放字节。本轮结论保持不变：**暂缓把候选列举接入只读诊断，保留 `reclaimable=unknown`，不新增 GC 执行能力**。

## 版本与环境

| 项目 | 值 | 说明 |
| --- | --- | --- |
| PikaNix | `0.1.0-dev.28`（[Cargo.toml](../../Cargo.toml)） | 当前 CLI 与源码版本；本次不改代码与版本号。 |
| 共同基线 | `09fff97` 加 2027-01-01 工作区未提交修改 | 与[团队交接](../superpowers/specs/2027-01-01-dsh-next-design.md)一致。 |
| 锁定 nixpkgs | `https://releases.nixos.org/nixos/26.11/nixos-26.11.2936.d33083e70a19/nixexprs.tar.xz`，narHash `sha256-XqV4e7MsWOcxW6pbiaMAGdJPAdGH+jvBebr6vhJhmAU=`（[flake.lock](../../flake.lock)） | 审核者提供的来宾按该锁定输入构建并测得 Nix 2.35.6；本轮无 nix，未在宿主机核对源码。 |
| 宿主机（本轮） | Debian GNU/Linux 13（trixie），Rust/Cargo 1.97.0 | 无 `nix`、无 `/dev/kvm`，未构建或运行 NixOS 来宾。 |
| 来宾（审核者提供） | 锁定 nixpkgs 与 KVM 的一次性 NixOS 来宾；`nix (Nix) 2.35.6`、`nix-store (Nix) 2.35.6`；Store 文件系统 `overlayfs`；查询用户 `alice`（uid 1000，gid 100）与 `nobody`（uid 65534） | **本轮未复测**；结果见任务 2。 |
| 来宾生效配置（审核者提供） | 对照版读到 10 项非空配置：`store=auto`、`sandbox=true`、`auto-optimise-store=false`、`keep-outputs=false`、`keep-derivations=true`、`gc-reserved-space=8388608`、`max-free=9223372036854775807`、`min-free=0`、`build-users-group=nixbld`、`use-xdg-base-directories=false` | 由 `nix --extra-experimental-features nix-command config show` 读取；仅修正报告类型的原版读到 `effective_config=null`。只代表来宾本机配置读数，未逐项证明守护进程内部状态。 |
| 正式运行路径 | P17 未改动 | P17 研究只向工作区新增本文档；`nix/space-study.nix`、`nix/space-study-runner.py` 和 Flake 接线只存在于隔离临时副本（原准备副本 `target/dsh-team/p17/repo`，审核者对照副本在 `target/p13-p17-audit.ETxjcjfD/study-control` 等目录），不进入正式 Flake、模块、能力注册表、用户指南或宿主脚本。工作区中其他并行任务的既有修改不计入本研究。 |

## 任务 1：先证明哪些数字不能互换

### 现有扫描预算与失败语义

本轮在宿主机分别运行以下两项测试，每次实际只执行一个测试，均通过（使用独立构建目录）：

```sh
cargo test --locked --lib nixos::space::tests::estimates_only_store_blocks_once_without_following_links_or_disclosing_names -- --exact
cargo test --locked --lib cli::report::tests::disk_warning_checks_each_filesystem_and_keeps_unknown_estimates -- --exact
```

结果：`1 passed; 0 failed`（分别 `finished in 0.00s` 与 `0.00s`，各 `179 filtered out`）。对应实现见 [space.rs](../../src/nixos/space.rs)、[report.rs](../../src/cli/report.rs) 与[诊断指南](../guide/diagnostics.md#怎样读检查结果)。

从实现与测试核对到的预算和语义：

- `inspect` 读取 `/` 和 `/nix/store` 的文件系统容量，并只扫描 `/nix/store`；扫描上限为 300,000 项。
- 目录深度以 `depth < 32` 限制（根目录为第 0 层）；遍历预算为 `min(剩余执行时限 / 2, 1 秒)`，在每次元数据读取间检查。
- 使用 `openat2` 的 `NO_XDEV`、`NO_SYMLINKS` 和 `NOFOLLOW`，不跨挂载点、不跟随符号链接；同一 `(dev, ino)` 只计一次分配块，用于避免硬链接重复计数；目录自身与条目均按 `st_blocks * 512` 累加。
- 达到条目上限、深度上限、时限，或遇到不可读条目、跨挂载点等情况时，`allocated` 为 `None`（显示为未知），没有把部分和当结果。
- 文件系统可用量按 `/` 与 `/nix/store` 各 10% 阈值单独判断；测试覆盖 `100/10` 不算低、`101/10` 算低、Store `100/9` 算低，并断言详情包含 `Store allocated estimate=512 B | reclaimable=unknown`。
- 当前代码不分析 GC 根，不列举候选，不运行任何 `nix-store --gc`，因此[诊断指南](../guide/diagnostics.md#怎样读检查结果)明确写着可回收量为 `unknown`。

### 四类数字的区别

| 数字 | 来源 | 实际含义 | 不能回答的问题 |
| --- | --- | --- | --- |
| 文件系统可用量 | `statvfs` 读 `/` 与 `/nix/store` | 文件系统总块数与普通用户可用字节 | 不能说明 Store 内哪些条目可删，也不能把两个文件系统的可用量相加。 |
| Store 分配块估算 | 有界遍历 `/nix/store`，对每个 inode 的 `st_blocks * 512` 去重后求和 | Store 条目的已分配块估算，包含目录，受预算约束 | 不是 NAR 字节，不是可回收量；共享物理块、其他根、并发写入和文件系统特性仍会使它与实际释放量不同。 |
| 闭包 NAR 字节 | `nix path-info --recursive --json` 导出的 `narSize` 求和 | 闭包序列化长度 | 不是文件系统已分配块；不包含其他根，也不反映硬链接或压缩/共享块。`plan preview` 本身也提示 `NAR sizes do not predict free disk space`。 |
| 可回收字节 | 需要根集合、共享块、并发和文件系统行为 | 实际运行 GC 前后真正释放的物理空间 | 本版不计算、不执行清理；现有输出保持 `reclaimable=unknown`。 |

### 反例一：闭包导出的 `Removed` 不等于可删除

最小夹具使用合成 Store 名，只作离线反例，不含真实用户目录或真实系统路径：旧系统 `OLD` 与另一个仍有效的根 `OTHER` 都引用 `X`；新系统 `NEW` 不引用 `X`，但仍引用共享项。两份导出都满足“单一系统根、全部条目可达”的闭包校验，`other-root.json` 额外表达另一条仍引用 `X` 的有效根，不参与本次两组比较。

复现方式（可在干净副本中重跑；写入合成 JSON 后仅运行只读的 `plan preview`）：

```sh
python3 - <<'PY'
import json
from pathlib import Path
base = Path("target/dsh-team/p17/closure")
base.mkdir(parents=True, exist_ok=True)
OLD = "/nix/store/11111111111111111111111111111111-nixos-system-before"
NEW = "/nix/store/22222222222222222222222222222222-nixos-system-after"
OTHER = "/nix/store/44444444444444444444444444444444-nixos-system-other"
X = "/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-x"
SHARED = "/nix/store/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb-shared"
def closure(root, extra):
    data = {
        root: {"narSize": 100, "references": [root, SHARED] + extra},
        SHARED: {"narSize": 10, "references": []},
    }
    for path in extra:
        data[path] = {"narSize": 20, "references": [SHARED]}
    return data
(base / "old.json").write_text(json.dumps(closure(OLD, [X]), indent=2) + "\n")
(base / "new.json").write_text(json.dumps(closure(NEW, []), indent=2) + "\n")
(base / "other-root.json").write_text(json.dumps(closure(OTHER, [X]), indent=2) + "\n")
orphan = "/nix/store/cccccccccccccccccccccccccccccccc-orphan"
broken = closure(OLD, [X])
broken[orphan] = {"narSize": 30, "references": []}
(base / "broken-island.json").write_text(json.dumps(broken, indent=2) + "\n")
PY
./target/debug/pikanix plan preview \
  target/dsh-team/p17/closure/old.json \
  target/dsh-team/p17/closure/new.json
```

实测输出（合成路径）：

```text
Unverified NixOS export comparison (no build or activation)
Baseline:  /nix/store/11111111111111111111111111111111-nixos-system-before
Candidate: /nix/store/22222222222222222222222222222222-nixos-system-after
Closure NAR bytes: 130 -> 110
Service and boot effects: Unknown. NAR sizes do not predict free disk space.
Added Store paths: 1
  100 B  /nix/store/22222222222222222222222222222222-nixos-system-after
Removed Store paths: 2
  100 B  /nix/store/11111111111111111111111111111111-nixos-system-before
  20 B  /nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-x
```

`other-root.json` 的根引用列表同时包含 `/nix/store/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa-x`。因此 `X` 出现在 `Removed` 只说明它不在 `NEW` 的闭包里，不说明没有任何有效根引用它，更不等于可以从 Store 删除。审核者提供的隔离来宾夹具中，被保留根引用的 `X` 在两条根和仅剩一条根时都不在 `--print-dead` 候选中；但该夹具的 `X` 是运行时 `nix-store --add` 创建的独立条目，不是本合成闭包的同一对象，且本轮未复测来宾。

### 反例二：硬链接删除一个名字不会释放其余链接

在宿主机临时普通文件上重新实测（本轮复跑；不是 Store 条目，也没有删除任何 Store 内容）：

```text
same inode: True
before: link-a exists=True inode=3 nlink=2 allocated=2097152 bytes
before: link-b exists=True inode=3 nlink=2 allocated=2097152 bytes
after unlink link-a: link-a exists=False
after unlink link-a: link-b exists=True inode=3 nlink=1 allocated=2097152 bytes
remaining content length: 2097152
after unlink both: link-a exists=False
after unlink both: link-b exists=False
```

删去 `link-a` 后 `link-b` 仍可读、内容不变；`nlink` 从 2 降到 1，分配块直到最后一个名字删除前都保留。一个只按路径累加 `st_blocks` 的算法会在两个名字之间重复计算；当前扫描按 inode 去重，但仍不能把 Store 分配块直接当作释放量。

### 失败反例与截断语义（宿主机实测）

1. 用缺少可达根的导出运行预览：

```sh
./target/debug/pikanix plan preview \
  target/dsh-team/p17/closure/old.json \
  target/dsh-team/p17/closure/broken-island.json
```

实测（本轮复测）：退出码 1，标准输出 0 字节，标准错误为 `cannot read the candidate closure`（原因 `expected one system root`）。失败时不打印半份 Added/Removed 报告，也没有任何写入。

2. 现有测试 `estimates_only_...` 把扫描项数上限降到 3 时，断言 `allocated` 为 `None` 而不是部分和；把 deadline 设为当前时刻时断言 `inspect_at` 返回错误。它们与 `disk_warning_...` 一起证明：截断、超时和权限/读取失败都必须保留未知，不能当作 0 字节。

独立复核者可以在干净副本重跑上面的闭包反例、硬链接脚本和这两项 `cargo test`；来宾结果见下节（审核者提供，本轮未复测），失败、超时、截断和权限路径的真实来宾结果仍未取得。

## 任务 2：隔离来宾实测（审核者提供，本轮未复测）

> **证据来源**　本节数据由独立审核者在具备 nix 与 `/dev/kvm` 的一次性 NixOS 来宾中运行取得（锁定 Nixpkgs、KVM、来宾与外网隔离）；来源为本地审核产物 `target/p13-p17-audit.ETxjcjfD/handoff/study-results.json`、`handoff/probes/study-control.diff` 与 `handoff/README.md` 的“P17 的实测边界”段。**本轮（第二轮修订）所在宿主机没有 nix 与 `/dev/kvm`，未运行来宾，也未复测这些结果。** 以下将“审核者观察”与“期望”分开列出，不把审核者结果写成本轮复测；本轮只更新并核对了附录 A/B 的对照版代码与语法（见“验证状态”）。

### 版本、配置与固定查询

- 两个来宾运行都记录到 `nix (Nix) 2.35.6`、`nix-store (Nix) 2.35.6`，Store 文件系统 `overlayfs`；查询用户为 `alice`（uid 1000，gid 100）和 `nobody`（uid 65534）。`studyfixvm` 只修正报告生成，`studycontrolvm` 在其上加入静置对照、重建链接和配置核对。
- 对照版通过单个进程 `nix --extra-experimental-features nix-command config show` 读取生效配置，并要求非空；得到 10 项：`store=auto`、`sandbox=true`、`auto-optimise-store=false`、`keep-outputs=false`、`keep-derivations=true`、`gc-reserved-space=8388608`、`max-free=9223372036854775807`、`min-free=0`、`build-users-group=nixbld`、`use-xdg-base-directories=false`。仅修正报告类型的原版读到 `effective_config=null`，所以附录旧断言“`effective_config` 键存在即通过”是验证缺口；本轮已改为要求非空。这些是来宾本机配置读数，未逐项证明守护进程内部状态。
- 只评估固定完整参数 `["nix-store", "--gc", "--print-dead"]`。样本均以该参数查询，没有回退到省略参数的命令，也没有运行实际 GC。
- 若退出码非零且错误文本表明不支持该选项，运行器立即把该样本标为 `unsupported`，并把后续样本标为 `not_run_after_unsupported`，不尝试省略 `--print-dead` 的 `--gc` 或其他替代命令；本次四个样本均为 `ok`，未触发该分支。
- 子进程实验上限为 5 秒和 1 MiB 合并输出。原版与对照版两次运行共八个样本都在限额内完成：退出码 0，耗时 171–390 ms，合并输出 7353–7629 字节；**未触发超时或截断**。
- 运行器在查询前记录 `nix_daemon_running=false`（`pgrep` 结果），而查询均成功。未核对这是测量时机还是 `pgrep` 不在来宾 PATH；该字段不作为环境结论。

### 夹具、对照与测量步骤

- 来宾使用可写、非 tmpfs 的临时 Store；测试驱动以 guest root 准备夹具和根，候选查询子进程降权到 `alice`（权限探测场景降权到 `nobody`）。
- 来宾中不增配 `trusted-users`、`sudo` 或宿主特权；不读取其他用户的私有目录；不运行实际 GC 删除、不删代际、不删除 Store 条目。
- 运行时用 `nix-store --add` 创建带随机私有标记的唯一 `X`、`Y`、`Z`；夹具不编进系统闭包。保留根位于来宾测试目录 `/home/alice/space-study/roots`，经 `/nix/var/nix/gcroots/auto` 的自动根链接形成间接根；不改真实用户根。初始状态：`X` 有两条有效根，`Y` 无根，`Z` 先有一条有效间接根，随后删除测试用中间链接留下悬空自动根。
- 四个样本的查询顺序：`two_x_roots`（`X` 两条根、`Y` 无根、`Z` 悬空根，alice 查询）→ 删除 `X` 的一条测试根 → `one_x_root_remaining`（alice）→ 给 `Y` 增加保留根 → `y_root_added`（alice）→ 重建 `Z` 的悬空自动根链接 → `permission_probe_nobody`（nobody）。
- 对照版在首次查询前和重建 `Z` 悬空链接后，各静置两秒并记录链接是否存在；两次都得到 `[true, true]`（原版没有这组对照）。
- 每个样本记录退出码、耗时、合并输出字节、状态、失败分类、查询前后的锁/临时记录/DB/根目录元数据，以及测试根状态和 `X`/`Y`/`Z` 条目可用性。原始输出只在内存中，报告只输出计数和是否包含测试路径。

### 样本结果（审核者提供，对照版）

| 场景 | 查询用户 | 候选数 | X 在候选中 | Y 在候选中 | Z 在候选中 | 耗时 / 合并输出 | 悬空 auto 链接（前→后） | auto 根条目（前→后） |
| --- | --- | ---: | --- | --- | --- | --- | --- | --- |
| `two_x_roots` | alice（1000） | 114 | 否 | 是 | 是 | 390 ms / 7602 B | 存在 → 消失 | 3→2 |
| `one_x_root_remaining` | alice（1000） | 114 | 否 | 是 | 是 | 221 ms / 7436 B | 缺失 → 缺失 | 1→1 |
| `y_root_added` | alice（1000） | 113 | 否 | 否 | 是 | 295 ms / 7353 B | 缺失 → 缺失 | 2→2 |
| `permission_probe_nobody`（重建悬空链接后） | nobody（65534） | 113 | 否 | 否 | 是 | 230 ms / 7629 B | 存在 → 消失 | 3→2 |

四个样本均为 `ok`、退出码 0。只修正报告类型的原版运行（没有静置对照与重建）得到相同的候选数与包含关系（114/114/113/113；`X` 均不在候选，`Y` 在前两个样本、`Z` 均在候选），耗时 171–309 ms、输出 7353–7602 字节；首次以 alice 查询同样使悬空链接消失（3→2），nobody 查询时链接已不在，故未再次观察到变化。

补充观察：

- **持久元数据变化**：alice 首次查询（`two_x_roots`）和 nobody 查询（`permission_probe_nobody`）前后，`z` 的悬空自动根链接由存在变为不存在，`/nix/var/nix/gcroots/auto` 条目数从 3 降到 2；这两次 `metadata_changes` 只列出 `auto_root_entries` 与 `gcroots_auto`，其余被观察的 `gc_lock`、`temproots`、`db_dir`、`db_sqlite`、`db_sqlite_wal`、`db_big_lock`、`gcroots`、`daemon_socket` 在该窗口未观察到变化。静置两秒的对照中链接仍保留。因此固定查询并非只读：它移除了悬空自动 GC 根链接并改写了 auto 根元数据；具体内部实现本轮未核对（无锁定版本源码与来宾）。
- **测试 Store 条目**：四个样本前后，`X`/`Y`/`Z` 三个测试 Store 条目的观测元数据（存在、是否目录、`nlink`、`blocks`）一致（`fixture_entries_intact=true`，均为普通文件、`blocks=8`、`nlink=1`）；未运行实际 GC，未删除 Store 条目。
- **候选数与字节**：114/113 只是这组夹具的候选条目计数，不是逻辑大小或释放字节；运行器在四个样本中均未解析到 Nix 自报的 would-be-freed 字节（`nix_reported_would_be_freed_bytes=null`），输出字节数只是命令输出长度。
- **快照过期**：给 `Y` 增加保留根后，`Y` 从前两个样本的候选变为不在候选；`comparison` 标记 `y_changed_between_samples=true`、`first_sample_stale_after_y_root_added=true`。第一次样本在状态变化后不再代表当前状态。
- **Z 的观察**：`Z` 只留下悬空自动根，四个样本中均在候选内；这与公开手册“悬空自动根被忽略”的描述一致，但锁定版本实现未核对。

### 期望与审核者观察对照

| 场景/检查 | 期望（设计假设） | 审核者提供的结果（本轮未复测） |
| --- | --- | --- |
| `two_x_roots` | `X` 不在候选，`Y` 在候选，`Z` 按实际记录 | `X` 否、`Y` 是、`Z` 是；悬空链接查询后消失 |
| `one_x_root_remaining` | 删除一条测试根后 `X` 仍不在候选 | `X` 否；候选数仍为 114 |
| `y_root_added` | 给 `Y` 增加保留根后 `Y` 不在候选；旧样本过期 | `Y` 否；候选数 113；旧样本标记过期 |
| 两次采样间给 `Y` 增加保留根 | 两次样本分别保留，变化后旧样本失效 | 已观察并标记；候选数由 114 变为 113 |
| 权限探针（nobody） | 观察权限不足或失败模式；不把失败当 0 候选 | 以 nobody 查询成功（`ok`、113 候选），**未触发权限拒绝** |
| 失败（退出非零且非权限/不支持） | 标为 `failed`，不输出候选列表 | 真实来宾未出现；审核者另用合成结果核对分类，保持空候选摘要 |
| 截断（合并输出超过 1 MiB） | 标为 `truncated`，停止子进程，未知，不解析部分列表 | 真实来宾未触发；仅合成结果分类核对 |
| 超时（超过 5 秒） | 标为 `timed_out`，停止进程组，未知 | 真实来宾未触发；仅合成结果分类核对 |
| 锁、临时记录、DB 和根目录副作用 | 查询前后元数据差异被记录；持久变化须单列 | 仅观察到自动根链接与 `gcroots/auto` 元数据变化；其余被观察项在该窗口未变 |
| 私有标记与路径泄露 | 导出报告和构建日志不含动态标记、用户目录或原始路径列表 | 报告隐私断言随对照版驱动通过；**构建日志隐私本轮未取得，待验证** |

审核者另用五种合成失败结果（权限拒绝、普通失败、不支持、截断、超时）单独核对分类，均保留空候选摘要（来源：审核 `README.md`；本轮未复跑）。这些是分类逻辑的核对，不能替代真实来宾中的权限拒绝、超时或截断运行。

### 锁定版本的实现与副作用核对（仍未验证）

未取得锁定 nixpkgs 中的 Nix 源码，本轮也没有来宾可执行 `nix-store --gc --print-dead`，因此以下都**未验证**：`--print-dead` 在锁定版本中的实现、查询为何移除悬空自动根链接、是否会在其他状态或版本改写锁/临时记录/DB、输出格式为何未解析到 would-be-freed 字节、完整成功时如何计入共享块、以及权限拒绝/超时/截断的真实行为。公开手册 [nix-store --gc](https://nix.dev/manual/nix/2.24/command-ref/nix-store/gc) 与 [nix-store --realise](https://nix.dev/manual/nix/2.24/command-ref/nix-store/realise) 只能作为设计假设来源，不能代替锁定版本的实测与源码核对。

## 分开回答三个问题与建议

### 1. 能否只读列举候选

**暂缓，不接入只读诊断。** 审核者提供的隔离来宾实测表明，普通用户 alice 和 nobody 都能执行固定查询并在实验限额内得到退出码 0 的输出；但查询本身移除了悬空的自动 GC 根链接并改写 `/nix/var/nix/gcroots/auto` 元数据，静置对照不出现该变化。仅凭这一点，候选列举就不满足“只读、无持久副作用”的前提；加上只覆盖一个 Nix 版本、一个文件系统和一组夹具，不能据此新增能力。候选列举仍不进入 `plan check`、`status` 或默认建议，也不写成“可删除清单”。

### 2. 能否给出可靠的逻辑大小

**当前不能。** `nix.store-space@1` 的 `allocated` 是受 30 万项、32 层和最多一秒约束的 Store 分配块估算，不是某个候选集合的逻辑大小；它不读取 GC 根，因此不知道哪些条目属于候选。闭包导出的 NAR 字节是序列化长度，硬链接、共享物理块、目录元数据、压缩与文件系统特性都会使它与分配块或可释放字节不同。候选数只是夹具中的路径条数，不是逻辑大小。下一轮最多考虑：对独立、显式选择的候选集合做有界统计，输出时明确标为估算，并保留未知和截断状态；仍不得把它当成实际释放字节。

### 3. 能否推导实际释放字节

**不能。** 候选集合与实际释放量之间至少隔着其他有效根、跨存活与候选集合的硬链接/共享块、并发写入、文件系统共享与去重、GC 顺序和部分失败。`plan preview` 的 `Removed` 或 NAR 差值、`nix.store-space@1` 的部分扫描、候选数 114/113、本次输出字节数，以及将来可能的候选列表都不能直接推出释放字节；本次运行器也没有取得 Nix 自报的 would-be-freed 字节。继续保持 `reclaimable=unknown`；本版不运行 GC，也不删除存储条目，不新增 GC 执行能力。若下一轮要测实际释放字节，只能在一次性隔离来宾里对测试夹具做前后测量，结果不写成用户承诺。

### 是否继续

**建议继续暂缓候选列举与任何可回收量承诺。** 审核者与对照版已完成一轮隔离来宾实验，并给出了支持暂缓的实测证据：固定查询伴随可观察的持久元数据变化，且只覆盖一个版本、一个文件系统、一组夹具。若要重新评估，至少需要补齐：

1. 在多个 Nix 版本、文件系统与策略下复测，包括权限拒绝、超时、截断的真实来宾场景；当前只有合成分类核对。
2. 从锁定版本源码核对移除悬空自动根的实现原因、是否还有其他持久写入或资源变化，以及完整成功时如何计入共享块。
3. 独立核对构建日志隐私与报告输出；当前审核汇总不含完整控制台日志。
4. 若要回答实际释放字节，只能在一次性隔离来宾对测试夹具做前后测量，且仍不写成用户承诺。

在这些证据补齐前，不扩大 `nix.store-space@1`，不把候选列举接入默认诊断和建议清单，也不新增 GC 执行能力。

## 权限、隐私与副作用边界

- **本轮宿主机**：只运行两项 Rust 库测试、离线闭包 `plan preview`、临时普通文件硬链接演示、附录代码语法抽取（不执行）和文档/差异检查；未运行 `nix`，未运行任何 GC，未删除代际或 Store 条目，未改启动项或宿主机配置，未增加 `trusted-users`、`sudo` 或特权，未读取其他用户私有目录。临时文件位于系统临时目录或 `target/dsh-team/p17/`（后者已被 `.gitignore` 忽略）。
- **审核者来宾**：只在一次性隔离来宾内创建测试 Store 条目和根；以 guest root 准备夹具，候选查询降权到 alice 或 nobody；不修改真实用户根，不改权限配置。实测观察到查询会移除测试用悬空自动根链接并改变 `/nix/var/nix/gcroots/auto` 元数据；其余与查询相关的内部变化若未被观察，仍列为未证实。本轮未运行来宾，未复测这些步骤。
- **日志**：宿主机反例使用合成 Store 名，不含真实私有路径；来宾运行器只输出计数、退出码和无敏感内容的失败分类，报告打印前有私有标记和用户目录检查。审核者提供的汇总不含原始路径列表、私有标记或完整控制台日志；构建日志的最终隐私复核仍需在具备 nix/kvm 的机器上执行，本轮未取得。

## 复现步骤

### 宿主机（无 nix 也可复现）

```sh
# 1. 现有扫描与报告测试，各执行一项
cargo test --locked --lib nixos::space::tests::estimates_only_store_blocks_once_without_following_links_or_disclosing_names -- --exact
cargo test --locked --lib cli::report::tests::disk_warning_checks_each_filesystem_and_keeps_unknown_estimates -- --exact

# 2. 闭包 Removed 反例（按“反例一”的脚本生成 old.json/new.json/other-root.json）
cargo build --locked
./target/debug/pikanix plan preview \
  target/dsh-team/p17/closure/old.json \
  target/dsh-team/p17/closure/new.json

# 3. 失败反例：把 new.json 换成含不可达岛的导出，stdout 应为空且非零退出
./target/debug/pikanix plan preview \
  target/dsh-team/p17/closure/old.json \
  target/dsh-team/p17/closure/broken-island.json

# 4. 临时普通文件硬链接演示见“反例二”，不使用 Store
```

本轮复测使用已有的 `./target/debug/pikanix` 和上述合成闭包文件；两项 `cargo test` 使用独立的 `CARGO_TARGET_DIR=target/dsh-team/p17-r2-target`。附录 A/B 的语法检查同样在临时目录完成：按代码围栏抽取到临时目录、与审核对照版比较、运行 `python3 -m py_compile`；不执行来宾脚本。

### 隔离来宾（需要 nix 与 kvm；本轮未运行）

1. 在干净副本中按附录 A、B 创建 `nix/space-study.nix`、`nix/space-study-runner.py`，并在副本 `flake.nix` 的 `packages.${system}` 中添加 `space-study`（见“夹具、对照与测量步骤”）。
2. 不要把这两个文件或 Flake 接线合并到正式工作区。
3. 在副本运行 `nix build .#space-study --no-link -L`，保存无敏感内容的报告与构建日志摘要；检查日志不含动态私有标记、用户目录或原始 Store/根路径。失败时不要粘贴原始路径列表。审核者用审核时快照的提取脚本和 `study-control.diff` 完成了对照版实验；本文修订后附录与审核快照不同，重跑时应从当前附录重新准备，不要复用旧的 `source.sha256` 校验。
4. 独立复核者在干净副本重跑：一个存活反例（闭包 `Removed` + 另一有效根引用 `X`）、一个失败反例（失败/权限不足/截断/超时之一），以及对照版的静置对照与重建链接步骤；核对所有未取得值仍标为未知。

## 验证状态

### 本轮（第二轮修订）宿主机实际运行

- 两项 `--lib` 测试：`1 passed; 0 failed`，分别 `finished in 0.00s`（各 `179 filtered out`）；使用独立构建目录。
- 离线闭包反例：`plan preview` 输出 `Removed Store paths: 2`（含 `X`），实际输出见上。
- 失败反例：退出码 1，标准输出 0 字节，标准错误为 `cannot read the candidate closure`（`expected one system root`）。
- 硬链接演示：本轮重新运行，输出见“反例二”；`nlink` 2→1，分配块保持不变。
- 补丁 03 核对：本轮改动前，工作区研究文档相对审核快照 `current` 仅把泄露检查的根路径转成字符串（`str(p)`）；报告隐私检查保留。
- 附录 A/B 对照修订：`effective_config` 要求非空，配置读取改为单个 `nix --extra-experimental-features nix-command config show` 进程；加入 `pre_query_control`/`pre_nobody_control` 对照断言。抽取到临时目录后，附录 A/B 与审核对照版 `study-control` 的两个文件逐字一致，`python3 -m py_compile` 通过；未在宿主机执行来宾脚本，未运行 nix。
- `git diff --check`：通过（跟踪文件）。本文档与任务书为未跟踪文件，另检查了行尾空白；没有暂存或提交。
- `python3 tools/check_docs.py ./target/debug/pikanix`：通过（513 本地引用/32 Markdown、30 回归引用、53 命令形式、10 能力）。
- 正式运行路径：P17 研究改动没有进入 `src/`、`nix/`、`flake.nix`、模块或能力注册；`nix/space-study.nix`、`nix/space-study-runner.py` 与 Flake 接线仅在隔离临时副本。

### 审核者提供的隔离来宾结果（本轮未复测）

- Nix 2.35.6、OverlayFS、生效配置非空（10 项）；alice 与 nobody 以固定完整参数查询均退出 0，耗时 171–390 ms，合并输出 7353–7629 字节。
- 候选数仅描述夹具：两条 X 根 114（X 否、Y 是、Z 是）；保留一条 X 根 114（X 否、Y 是、Z 是）；增加 Y 根 113（X 否、Y 否、Z 是）；重建悬空链接后以 nobody 查询 113（X 否、Y 否、Z 是）。
- 查询后悬空自动 GC 根链接消失（alice 与 nobody 各一次，auto 根条目 3→2）；两次静置两秒对照保留链接（`[true, true]`）；三个测试 Store 条目的观测元数据保持不变；其余被观察的锁/临时记录/DB/socket 在该窗口未观察到变化。
- 审核者另用五种合成失败结果核对分类（权限拒绝、普通失败、不支持、截断、超时），保持空候选摘要；这些不是真实来宾失败场景。

### 仍未验证

- 其他 Nix 版本、文件系统（本轮仅 Nix 2.35.6 / OverlayFS）、策略或 store 配置下的行为。
- 权限拒绝、超时、截断在真实来宾中的运行；当前真实样本均成功，只有合成分类核对。
- 实际释放字节：未运行释放测试，未测量 GC 前后空间；不把候选数、NAR 字节、输出字节或 Nix 自报的 would-be-freed（本次为 null）当作用户可释放空间。
- 构建日志隐私：审核汇总不含完整控制台日志，本轮未取得来宾构建日志。
- 查询内部机制：为何移除悬空自动根链接、其他潜在持久写入、共享块计入方式；本轮未取得锁定版本源码与来宾。
- 本机阻塞：无 `nix`、无 `/dev/kvm`；来宾 `nix build .#space-study --no-link -L` 与真实失败场景本轮未运行。

## 参考

- [架构草案 v0.8](./architecture.md) 第 1、2、5、10 节与[团队交接](../superpowers/specs/2027-01-01-dsh-next-design.md)
- [诊断指南](../guide/diagnostics.md#怎样读检查结果)、[预览与跟踪系统变更](../system/changes.md)
- 现有实现：[space.rs](../../src/nixos/space.rs)、[report.rs](../../src/cli/report.rs)、[preview.rs](../../src/cli/plan/preview.rs)、[checks.rs](../../src/storage/json/checks.rs)
- 现有测试：[check_preview_cli.rs](../../tests/check_preview_cli.rs)、`space.rs` 与 `report.rs` 的单元测试
- 公开 Nix 手册背景资料：[nix-store --gc](https://nix.dev/manual/nix/2.24/command-ref/nix-store/gc)、[nix-store --realise](https://nix.dev/manual/nix/2.24/command-ref/nix-store/realise)（背景资料；本轮未对锁定版本核对）
- 审核者提供的交接摘要：本地审核目录 `target/p13-p17-audit.ETxjcjfD/handoff/`（未入库，含 `study-results.json`、`probes/study-control.diff` 与 `README.md`；见“证据来源与本轮边界”）
- [执行器 VM 的可写 Store 与用户设置](../../nix/vm-test.nix)（仅参考模式，未复制破坏性步骤）

## 附录 A：隔离副本 `nix/space-study.nix`（对照版；审核者曾在隔离来宾中运行，本轮未运行）

> 以下为隔离副本定义，已按 `study-control.diff` 更新为审核者的对照版。本机无 nix，本轮未执行 `nix flake check` 或 `nix build`；审核者曾在隔离来宾中运行该对照版并得到任务 2 的结果。本轮抽取本附录与审核者 `study-control` 副本逐字比较一致，并对其中的 Python 部分做了语法检查。

```nix
{ pkgs }:
{
  name = "pikanix-space-study";

  # Disposable guest only: the store is writable only inside this VM and the
  # fixtures/roots are created at runtime. No host activation or GC is involved.
  nodes.machine = { pkgs, ... }: {
    virtualisation.writableStore = true;
    virtualisation.writableStoreUseTmpfs = false;
    environment.systemPackages = [
      pkgs.coreutils
      pkgs.python3Minimal
      pkgs.util-linux
    ];
    # Bake in only the sanitized study helper, never fixture Store paths or roots.
    environment.etc."space-study-runner.py".text = builtins.readFile ./space-study-runner.py;
    users.users.alice = {
      uid = 1000;
      isNormalUser = true;
      home = "/home/alice";
    };
  };

  testScript = ''
    import json
    import re

    machine.start(allow_reboot=True)
    machine.wait_for_unit("multi-user.target")

    with subtest("read-only GC candidate listing and private-marker leak checks"):
        status, output = machine.execute("python3 /etc/space-study-runner.py")
        assert status == 0, output
        report = json.loads(output)
        assert report["status"] == "complete", report

        marker_status, marker_file = machine.execute("cat /home/alice/space-study/private/marker")
        assert marker_status == 0, "private marker missing"
        marker = marker_file.strip()
        assert re.fullmatch(r"[0-9a-f]{24}", marker), "private marker malformed"
        assert marker not in output, "private marker leaked in runner output"
        assert "/home/alice" not in output, "user directory leaked in runner output"

        assert report["candidate_query"] == ["nix-store", "--gc", "--print-dead"], report
        environment = report["environment"]
        assert environment["query_user"] == "alice", environment
        assert environment["query_uid"] == 1000 and environment["query_user_exists"], environment
        assert environment["nix_version"], environment
        assert environment["store_fstype"], environment
        assert environment["effective_config"], environment

        fixture = report["fixture"]
        assert fixture["store_entries_created"] == {"x": True, "y": True, "z": True}, fixture
        assert fixture["initial_live_roots"] == {"x": 2, "y": 0, "z": 1}, fixture
        assert fixture["z_valid_indirect_root"]["auto_resolves"] is True, fixture
        dangling = fixture["z_dangling_indirect_root"]
        assert dangling["auto_link_exists"] and not dangling["intermediate_exists"], dangling
        assert not dangling["auto_resolves"], dangling

        samples = report["samples"]
        assert [sample["scenario"] for sample in samples] == [
            "two_x_roots",
            "one_x_root_remaining",
            "y_root_added",
            "permission_probe_nobody",
        ], samples
        for sample in samples:
            assert sample["candidate_query"] == ["nix-store", "--gc", "--print-dead"], sample
            if sample["status"] != "not_run_after_unsupported":
                assert sample["combined_output_bytes"] <= 1024 * 1024, sample
                assert sample["elapsed_ms"] >= 0, sample
        if any(sample["status"] == "unsupported" for sample in samples):
            assert report["unsupported_stop"] is True, report
            index = next(
                index for index, sample in enumerate(samples) if sample["status"] == "unsupported"
            )
            assert all(
                sample["status"] == "not_run_after_unsupported" for sample in samples[index + 1 :]
            ), samples

        comparison = report["comparison"]
        baseline = samples[0]
        if baseline["status"] == "ok":
            assert comparison["x_not_candidate_with_two_roots"] is True, comparison
            assert comparison["y_candidate_without_root"] is True, comparison
            assert "z_observed_in_baseline_candidates" in comparison, comparison
        if samples[1]["status"] == "ok":
            assert comparison["x_not_candidate_with_one_root"] is True, comparison
        if samples[2]["status"] == "ok":
            assert comparison["y_not_candidate_after_root_added"] is True, comparison
        if baseline["status"] == "ok" and samples[2]["status"] == "ok":
            assert comparison["y_changed_between_samples"] is True, comparison
            assert comparison["first_sample_stale_after_y_root_added"] is True, comparison
        if samples[3]["status"] != "not_run_after_unsupported":
            assert comparison["permission_probe_status"] == samples[3]["status"], comparison

        serialized = json.dumps(report, sort_keys=True)
        assert marker not in serialized, "private marker leaked into report"
        assert "/home/alice" not in serialized, "user directory leaked into report"
        assert report["pre_query_control"] == [True, True]
        assert report["pre_nobody_control"] == [True, True]
        print(serialized)
  '';
}
```

## 附录 B：隔离副本 `nix/space-study-runner.py`（对照版；审核者曾在隔离来宾中运行，本轮只做语法检查）

> 以下为对照版运行器；本机无 nix 与 `/dev/kvm`，本轮未执行来宾脚本。抽取后的 Python 已通过 `python3 -m py_compile`，并与审核者 `study-control` 副本逐字一致。

```python
#!/usr/bin/env python3
"""Disposable-guest study of read-only GC candidate listing.

The runner is executed by the NixOS test driver as guest root so it can create
throw-away GC roots and drop the query child to ordinary user alice. It never
runs a destructive GC, never deletes Store entries and never prints raw Store
or root paths. Raw query bytes stay in this process's memory.
"""

from __future__ import annotations

import errno
import json
import os
import pwd
import re
import secrets
import selectors
import signal
import stat
import subprocess
import time
from pathlib import Path

STUDY = Path("/home/alice/space-study")
PRIVATE = STUDY / "private"
INPUTS = STUDY / "inputs"
ROOTS = STUDY / "roots"
AUTO_ROOTS = Path("/nix/var/nix/gcroots/auto")
STORE = Path("/nix/store")

QUERY = ["nix-store", "--gc", "--print-dead"]
ALICE_UID = 1000
ALICE_GID = 1000
ALICE_GROUPS = (1000,)
NOBODY_UID = 65534
NOBODY_GID = 65534
NOBODY_GROUPS = (65534,)
LIMIT_SECONDS = 5.0
LIMIT_BYTES = 1024 * 1024
PATH = "/run/current-system/sw/bin:/nix/var/nix/profiles/default/bin:/usr/bin:/bin"

CONFIG_KEYS = {
    "store",
    "sandbox",
    "auto-optimise-store",
    "keep-outputs",
    "keep-derivations",
    "gc-reserved-space",
    "max-free",
    "min-free",
    "build-users-group",
    "use-xdg-base-directories",
}

WATCHED = [
    ("gc_lock", "/nix/var/nix/gc.lock"),
    ("temproots", "/nix/var/nix/temproots"),
    ("db_dir", "/nix/var/nix/db"),
    ("db_sqlite", "/nix/var/nix/db/db.sqlite"),
    ("db_sqlite_wal", "/nix/var/nix/db/db.sqlite-wal"),
    ("db_big_lock", "/nix/var/nix/db/big-lock"),
    ("gcroots", "/nix/var/nix/gcroots"),
    ("gcroots_auto", "/nix/var/nix/gcroots/auto"),
    ("daemon_socket", "/nix/var/nix/daemon-socket/socket"),
]
COUNTED = [
    ("db_dir_entries", "/nix/var/nix/db"),
    ("gcroots_entries", "/nix/var/nix/gcroots"),
    ("auto_root_entries", "/nix/var/nix/gcroots/auto"),
]


def run_command(argv):
    try:
        return subprocess.run(argv, capture_output=True, text=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        return None


def effective_config():
    for argv in (["nix", "--extra-experimental-features", "nix-command", "config", "show"],):
        result = run_command(argv)
        if result is None or result.returncode != 0 or not result.stdout:
            continue
        selected = {}
        for line in result.stdout.splitlines():
            match = re.match(r"^([a-z0-9-]+)\s*=\s*(.*)$", line)
            if match and match.group(1) in CONFIG_KEYS:
                selected[match.group(1)] = match.group(2)
        return selected
    return None


def version_of(argv):
    result = run_command(argv)
    if result is not None and result.returncode == 0 and result.stdout.strip():
        return result.stdout.strip()
    return None


def resolve_user(name, fallback_uid, fallback_gid):
    try:
        entry = pwd.getpwnam(name)
        return entry.pw_uid, entry.pw_gid, tuple(os.getgrouplist(name, entry.pw_gid))
    except (KeyError, OSError):
        return fallback_uid, fallback_gid, (fallback_gid,)


def environment():
    nix_version = version_of(["nix", "--version"]) or version_of(["nix-store", "--version"])
    nix_store_version = version_of(["nix-store", "--version"])
    store_fstype = run_command(["stat", "-f", "-c", "%T", str(STORE)])
    daemon = run_command(["pgrep", "-x", "nix-daemon"])
    try:
        entry = pwd.getpwuid(ALICE_UID)
        alice_exists = entry.pw_name == "alice"
    except KeyError:
        alice_exists = False
    return {
        "nix_version": nix_version,
        "nix_store_version": nix_store_version,
        "query_user": "alice",
        "query_uid": ALICE_UID,
        "query_gid": ALICE_GID,
        "query_user_exists": alice_exists,
        "store_fstype": store_fstype.stdout.strip() if store_fstype and store_fstype.returncode == 0 else None,
        "nix_daemon_running": bool(daemon and daemon.returncode == 0),
        "effective_config": effective_config(),
    }


def metadata():
    observed = {}
    for label, raw in WATCHED:
        try:
            st = os.lstat(raw)
            observed[label] = {
                "exists": True,
                "size": st.st_size,
                "mode": stat.S_IMODE(st.st_mode),
                "mtime_ns": st.st_mtime_ns,
            }
        except OSError as error:
            observed[label] = {
                "exists": False if error.errno == errno.ENOENT else None,
                "errno": error.errno,
            }
    for label, raw in COUNTED:
        try:
            with os.scandir(raw) as entries:
                observed[label] = sum(1 for _ in entries)
        except OSError as error:
            observed[label] = None if error.errno == errno.ENOENT else "unavailable"
    return observed


def changed(before, after):
    return sorted(label for label in before.keys() | after.keys() if before.get(label) != after.get(label))


def indirect_state(intermediate, auto):
    return {
        "intermediate_exists": os.path.lexists(intermediate),
        "auto_link_exists": os.path.islink(auto),
        "auto_target_is_intermediate": os.path.islink(auto) and os.readlink(auto) == str(intermediate),
        "auto_resolves": os.path.exists(auto),
    }


def root_states(root_paths):
    return {label: indirect_state(intermediate, auto) for label, (intermediate, auto) in root_paths.items()}


def entry_state(path):
    try:
        st = os.lstat(path)
        return {
            "exists": True,
            "is_dir": stat.S_ISDIR(st.st_mode),
            "nlink": st.st_nlink,
            "blocks": st.st_blocks,
        }
    except OSError as error:
        return {"exists": False, "is_dir": False, "nlink": None, "blocks": None, "errno": error.errno}


def entry_states(targets):
    return {label: entry_state(path) for label, path in targets.items()}


def add_indirect_root(label, store_path, root_paths):
    intermediate, auto = root_paths[label]
    if os.path.lexists(intermediate):
        os.unlink(intermediate)
    os.symlink(str(store_path), intermediate)
    os.chown(intermediate, ALICE_UID, ALICE_GID, follow_symlinks=False)
    if os.path.lexists(auto):
        os.unlink(auto)
    os.symlink(str(intermediate), auto)


def remove_indirect_root(label, root_paths, keep_auto=False):
    intermediate, auto = root_paths[label]
    if os.path.lexists(intermediate):
        os.unlink(intermediate)
    if not keep_auto and os.path.lexists(auto):
        os.unlink(auto)


def add_store_entries(marker):
    created = {}
    for label in ("x", "y", "z"):
        source = INPUTS / f"space-study-{marker}-{label}"
        source.write_text(f"{marker}:{label}\n")
        os.chown(source, ALICE_UID, ALICE_GID)
        result = subprocess.run(
            ["nix-store", "--add", str(source)],
            capture_output=True,
            text=True,
            timeout=30,
        )
        if result.returncode != 0:
            raise RuntimeError("store_add_failed")
        lines = [line.strip() for line in result.stdout.splitlines() if line.strip()]
        if not lines:
            raise RuntimeError("store_add_empty")
        created[label] = lines[-1]
    return created


def query_limited(uid, gid, groups, home):
    def demote():
        os.setgroups(list(groups))
        os.setgid(gid)
        os.setuid(uid)

    env = {
        "PATH": PATH,
        "HOME": home,
        "USER": "alice" if uid == ALICE_UID else "nobody",
        "LOGNAME": "alice" if uid == ALICE_UID else "nobody",
        "NIX_REMOTE": "daemon",
        "XDG_RUNTIME_DIR": "/tmp",
    }
    start = time.monotonic()
    proc = subprocess.Popen(
        QUERY,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=env,
        preexec_fn=demote,
        start_new_session=True,
    )
    selector = selectors.DefaultSelector()
    selector.register(proc.stdout, selectors.EVENT_READ)
    data = bytearray()
    truncated = False
    timed_out = False
    try:
        while True:
            remaining = LIMIT_SECONDS - (time.monotonic() - start)
            if remaining <= 0:
                timed_out = True
                break
            if selector.select(timeout=min(remaining, 0.1)):
                chunk = os.read(proc.stdout.fileno(), 65536)
                if not chunk:
                    break
                data.extend(chunk)
                if len(data) > LIMIT_BYTES:
                    del data[LIMIT_BYTES:]
                    truncated = True
                    break
            elif proc.poll() is not None:
                break
    finally:
        selector.close()
        if proc.poll() is None:
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        try:
            proc.wait(timeout=2)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()
        proc.stdout.close()
    elapsed_ms = int((time.monotonic() - start) * 1000)
    return {
        "exit_code": proc.returncode,
        "elapsed_ms": elapsed_ms,
        "output_bytes": len(data),
        "timed_out": timed_out,
        "truncated": truncated,
        "data": bytes(data),
    }


def classify(result):
    if result["timed_out"]:
        return "timed_out", None
    if result["truncated"]:
        return "truncated", None
    if result["exit_code"] == 0:
        return "ok", None
    text = result["data"].decode("utf-8", "replace").lower()
    for marker in (
        "unrecognized option",
        "unrecognised option",
        "unknown option",
        "unrecognized flag",
        "unrecognised flag",
        "unknown flag",
        "invalid option",
        "invalid flag",
        "unexpected argument",
        "not supported",
        "unsupported",
    ):
        if marker in text:
            return "unsupported", "unsupported_option"
    if "permission denied" in text or "operation not permitted" in text or "access denied" in text:
        return "permission_denied", "permission"
    if "lock" in text:
        return "failed", "lock"
    if "database" in text or "sqlite" in text:
        return "failed", "database"
    return "failed", "other"


def parse_candidates(data, targets):
    listed = set()
    freed = None
    for line in data.decode("utf-8", "replace").splitlines():
        stripped = line.strip()
        if stripped.startswith("/nix/store/"):
            listed.add(stripped)
        match = re.search(r"(\d+)\s+bytes would be freed", stripped)
        if match:
            freed = int(match.group(1))
    return {
        "candidate_count": len(listed),
        "contains": {label: path in listed for label, path in targets.items()},
        "nix_reported_would_be_freed_bytes": freed,
    }


def run_sample(sequence, label, uid, gid, groups, home, targets, root_paths):
    before_metadata = metadata()
    before_roots = root_states(root_paths)
    before_entries = entry_states(targets)
    result = query_limited(uid, gid, groups, home)
    after_metadata = metadata()
    after_roots = root_states(root_paths)
    after_entries = entry_states(targets)
    status, failure_kind = classify(result)
    sample = {
        "sequence": sequence,
        "scenario": label,
        "query_uid": uid,
        "candidate_query": QUERY,
        "status": status,
        "exit_code": result["exit_code"],
        "elapsed_ms": result["elapsed_ms"],
        "combined_output_bytes": result["output_bytes"],
        "output_limit_bytes": LIMIT_BYTES,
        "timeout_seconds": LIMIT_SECONDS,
        "failure_kind": failure_kind,
        "metadata_before": before_metadata,
        "metadata_after": after_metadata,
        "metadata_changes": changed(before_metadata, after_metadata),
        "root_states_before": before_roots,
        "root_states_after": after_roots,
        "store_entries_before": before_entries,
        "store_entries_after": after_entries,
    }
    if status == "ok":
        sample["candidate_summary"] = parse_candidates(result["data"], targets)
    else:
        sample["candidate_summary"] = None
    return sample


def main():
    global ALICE_UID, ALICE_GID, ALICE_GROUPS, NOBODY_UID, NOBODY_GID, NOBODY_GROUPS
    report = {
        "study": "store-space-candidate-listing",
        "schema": 1,
        "candidate_query": QUERY,
        "limits": {"seconds": LIMIT_SECONDS, "combined_output_bytes": LIMIT_BYTES},
        "query_mode": "ordinary user alice, fixed complete argv, no fallback",
        "raw_output": "memory only; no raw path lists exported",
    }
    stage = "environment"
    marker = None
    store_paths = {}
    root_paths = {}
    try:
        ALICE_UID, ALICE_GID, ALICE_GROUPS = resolve_user("alice", ALICE_UID, ALICE_GID)
        NOBODY_UID, NOBODY_GID, NOBODY_GROUPS = resolve_user("nobody", NOBODY_UID, NOBODY_GID)
        report["environment"] = environment()
        if not report["environment"]["query_user_exists"]:
            raise RuntimeError("alice_missing")
        for directory in (STUDY, PRIVATE, INPUTS, ROOTS):
            directory.mkdir(parents=True, exist_ok=True)
            os.chown(directory, ALICE_UID, ALICE_GID)
            os.chmod(directory, 0o700 if directory == PRIVATE else 0o755)
        AUTO_ROOTS.mkdir(parents=True, exist_ok=True)

        stage = "marker"
        marker = secrets.token_hex(12)
        marker_file = PRIVATE / "marker"
        marker_file.write_text(marker + "\n")
        os.chown(marker_file, ALICE_UID, ALICE_GID)
        os.chmod(marker_file, 0o600)

        stage = "store_fixtures"
        store_paths = add_store_entries(marker)
        root_paths = {
            "x_a": (
                ROOTS / f"space-study-{marker}-x-a",
                AUTO_ROOTS / f"space-study-{marker}-x-a",
            ),
            "x_b": (
                ROOTS / f"space-study-{marker}-x-b",
                AUTO_ROOTS / f"space-study-{marker}-x-b",
            ),
            "y": (
                ROOTS / f"space-study-{marker}-y",
                AUTO_ROOTS / f"space-study-{marker}-y",
            ),
            "z": (
                ROOTS / f"space-study-{marker}-z",
                AUTO_ROOTS / f"space-study-{marker}-z",
            ),
        }
        stage = "roots"
        add_indirect_root("x_a", store_paths["x"], root_paths)
        add_indirect_root("x_b", store_paths["x"], root_paths)
        add_indirect_root("z", store_paths["z"], root_paths)
        report["fixture"] = {
            "store_entries_created": {label: entry_state(path)["exists"] for label, path in store_paths.items()},
            "initial_live_roots": {"x": 2, "y": 0, "z": 1},
            "root_states_before_z_invalidation": root_states(root_paths),
            "z_valid_indirect_root": root_states(root_paths)["z"],
        }
        remove_indirect_root("z", root_paths, keep_auto=True)
        report["fixture"]["root_states_after_z_invalidation"] = root_states(root_paths)
        report["fixture"]["z_dangling_indirect_root"] = root_states(root_paths)["z"]
        report["fixture"]["y_no_root"] = root_states(root_paths)["y"]
        report["fixture"]["store_entries_available_after_setup"] = entry_states(store_paths)

        samples = []
        stopped = False
        sequence = 1

        def collect(label, uid, gid, groups, home):
            nonlocal stopped, sequence
            if stopped:
                samples.append(
                    {
                        "sequence": sequence,
                        "scenario": label,
                        "status": "not_run_after_unsupported",
                        "candidate_summary": None,
                    }
                )
            else:
                samples.append(
                    run_sample(sequence, label, uid, gid, groups, home, store_paths, root_paths)
                )
                if samples[-1]["status"] == "unsupported":
                    stopped = True
            sequence += 1
            return samples[-1]

        stage = "samples"
        def control():
            before = root_states(root_paths)["z"]["auto_link_exists"]
            time.sleep(2.0)
            after = root_states(root_paths)["z"]["auto_link_exists"]
            return [before, after]
        report["pre_query_control"] = control()
        two_roots = collect("two_x_roots", ALICE_UID, ALICE_GID, ALICE_GROUPS, "/home/alice")
        remove_indirect_root("x_a", root_paths)
        one_root = collect(
            "one_x_root_remaining", ALICE_UID, ALICE_GID, ALICE_GROUPS, "/home/alice"
        )
        add_indirect_root("y", store_paths["y"], root_paths)
        y_root_added = collect(
            "y_root_added", ALICE_UID, ALICE_GID, ALICE_GROUPS, "/home/alice"
        )
        add_indirect_root("z", store_paths["z"], root_paths)
        remove_indirect_root("z", root_paths, keep_auto=True)
        report["pre_nobody_control"] = control()
        permission_probe = collect(
            "permission_probe_nobody", NOBODY_UID, NOBODY_GID, NOBODY_GROUPS, "/"
        )

        report["samples"] = samples
        report["unsupported_stop"] = stopped
        comparison = {}
        if two_roots["status"] == "ok":
            contains = two_roots["candidate_summary"]["contains"]
            comparison["x_not_candidate_with_two_roots"] = not contains["x"]
            comparison["y_candidate_without_root"] = contains["y"]
            comparison["z_observed_in_baseline_candidates"] = contains["z"]
        if one_root["status"] == "ok":
            comparison["x_not_candidate_with_one_root"] = not one_root["candidate_summary"]["contains"]["x"]
        if y_root_added["status"] == "ok":
            comparison["y_not_candidate_after_root_added"] = not y_root_added["candidate_summary"]["contains"]["y"]
        if two_roots["status"] == "ok" and y_root_added["status"] == "ok":
            comparison["y_changed_between_samples"] = (
                two_roots["candidate_summary"]["contains"]["y"]
                != y_root_added["candidate_summary"]["contains"]["y"]
            )
            comparison["first_sample_stale_after_y_root_added"] = True
        if permission_probe["status"] != "not_run_after_unsupported":
            comparison["permission_probe_status"] = permission_probe["status"]
        report["comparison"] = comparison
        report["status"] = "complete"
    except Exception as error:  # Keep raw paths out of the failure report.
        report["status"] = "blocked"
        report["stage"] = stage
        report["error_class"] = type(error).__name__
        if isinstance(error, OSError):
            report["errno"] = error.errno
        if isinstance(error, RuntimeError) and str(error).startswith(("alice_", "store_add_")):
            report["reason"] = str(error)
        serialized = json.dumps(report, sort_keys=True)
        if marker is not None and marker in serialized:
            report = {"study": report["study"], "status": "blocked", "stage": "marker_leak", "marker_leaked": True}
            serialized = json.dumps(report, sort_keys=True)
        print(serialized)
        return 1

    serialized = json.dumps(report, sort_keys=True)
    sensitive = [marker, *store_paths.values(), *(str(p) for pair in root_paths.values() for p in pair)]
    if any(value in serialized for value in sensitive):
        safe = {"study": report["study"], "status": "blocked", "stage": "report_leak"}
        print(json.dumps(safe, sort_keys=True))
        return 1
    print(serialized)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
```
