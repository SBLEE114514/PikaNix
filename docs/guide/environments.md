# 先试用，再决定是否保留

[文档索引](../README.md)

想在项目里用 jq 处理 JSON、用 ripgrep 搜索文本，或用 yq-go 从 YAML 取值，可以先运行离线示例。满意后，再决定只用这一次、加入项目开发环境、供一个账号使用，还是交给管理员纳入全机配置。试用、保存声明、显式选择读取和应用配置需要分别决定。这里的操作都能在关闭 AI 时使用。

## 先看终端里的程序来自哪里

`pikanix env which PROGRAM` 回答另一个问题：当前终端的 `PATH` 让 Shell 先找到哪个同名程序，以及解析后的真实路径是否位于 Nix Store。它不需要先有试用记录，也不读取系统上启用的环境模块。命令只读取本进程的 `PATH` 和文件元数据，不运行该程序，不调用 Shell、`which` 或 `nix`，也不扫描项目或解析启动脚本。它不创建任务或状态目录。

```sh
pikanix env which rg
```

示意输出（实际路径因机器而异）：

```text
Search: this process's PATH only. Trials, declarations, enabled modules and target programs are not consulted.
First executable: "/home/alice/.nix-profile/bin/rg"
Resolved path: "/nix/store/11111111111111111111111111111111-ripgrep-15/bin/rg"
Store entry: "/nix/store/11111111111111111111111111111111-ripgrep-15"
Only this observation: it does not prove who installed the program, which configuration selected it, which version or source it came from, or that it is trustworthy.
```

可靠命中位于 Store 外时同样返回 0，只标明没有 Store 条目。若解析结果在 `/nix/store` 内却无法辨认为有效条目，输出会明确说明。下面是命中 Store 外文件的例子。

```text
First executable: "/usr/local/bin/tool"
Resolved path: "/usr/local/bin/tool"
Store entry: none; resolved path is outside /nix/store
```

- 这里的**程序名**是 Shell 实际调用的名字，例如 `rg`；`pikanix env try` 接收的是**试用工具名**，例如 `ripgrep`。两个入口接受的名称不同。
- 搜索顺序与 `env verify` 相同：前面目录中的同名可执行文件优先，Store 中较晚的同名文件不会越过它；普通缺项、不可读目录（与 Shell 一样按权限跳过）、不可执行文件和断链会被跳过。遇到循环符号链接、除权限不足以外的 I/O 错误或其他无法判断优先级的情况时停止，显示 `unverified` 并以非零状态退出，不会改选后面的文件。
- 空 `PATH` 分量和相对目录按当前工作目录解释；`PATH` 不存在会单独报错。程序名只接受一个 1–255 字节的 ASCII 名称，首字符为字母、数字或下划线，其余可用字母、数字、下划线、`.`、`+`、`-`。路径、通配符、空格和附加参数都会被拒绝。
- 控制字符和非 UTF-8 路径以转义形式显示；错误信息也不会原样输出控制字符或完整 `PATH`。
- Store 条目只说明解析后的文件属于哪个输出路径，不能证明包名、版本来源、安装者或加载了哪份配置。Store 外文件即使同名也不能据此推断包名。命令不展开别名或 Shell 函数，也不检查包装脚本内部最终调用的目标：首个命中若是包装脚本，`Resolved path` 只指向该脚本自身。
- 没有命中、缺少 `PATH`、首个可执行文件无法核实或程序名不合法时以非零状态退出，并显示 `Store entry: unknown`，不会猜测 Store 归属。

已保存声明时，下文[核对效果与恢复](#核对效果与恢复)中的 `pikanix env verify` 会把首个命中与声明的输出比对。`env which` 只作本次只读观测，不改变声明、任务或权限，也不把 `PATH` 交给 Agent 或模型。

## 先试一个工具

管理员在 [NixOS 模块](../system/execution.md#模块配置)中分别填写允许试用的用户 UID。名单默认为空。每项工具的名单独立生效：已允许 jq 或 ripgrep 的用户仍需单独列入 yq-go 名单。示例允许 UID 1000 试用三项工具。

```nix
services.pikanix = {
  enable = true;
  tryJqUsers = [ 1000 ];
  tryRipgrepUsers = [ 1000 ];
  tryYqGoUsers = [ 1000 ];
};
```

构建该系统时，Nix 会把选中的可执行文件、运行依赖和 Bubblewrap 放入 Store，可能下载依赖并占用磁盘。试用选项本身不会把工具加入系统 `PATH`。在已启用模块的 NixOS 上，使用自己的交互终端执行一项操作。

```sh
pikanix env try jq
```

按提示核对任务号、操作和固定的 Store 路径。默认输入 `yes` 批准一次，已有匹配的长期允许规则时可免去询问。工具使用不同的权限。试用会保存本地任务和观察结果，默认不分配 Agent。

| 命令 | 受管能力 | 固定示例和预期结果 |
| --- | --- | --- |
| `pikanix env try jq` | `nix.try-jq@1` | 从内置 JSON 中取出已就绪的名字，得到 `pika` |
| `pikanix env try ripgrep` | `nix.try-ripgrep@1` | 用 `rg` 搜索内置文本，得到 `2:ready: pika` |
| `pikanix env try yq-go` | `nix.try-yq-go@1` | 从内置 YAML 示例中读取端口值，得到 `8080` |

执行器只运行固定的程序、参数和输入。yq-go 使用单独的授权、试用记录和声明文件；已有 jq 或 ripgrep 的长期规则、批准或声明不能证明 yq-go 试用成功。试用沙箱以只读方式挂载工具依赖，不挂载项目或家目录，不连接外部网络。启用试用时用户执行器也使用独立的网络命名空间。Bubblewrap 通过 Netlink 设置隔离环境中的回环接口。沙箱无法建立时停止，不退回普通命令。试用未加入自动建议或只读诊断组。

后续示例假定试用任务为 **1**，声明任务为 **2**。请换成实际编号。

- 忘记编号时用 `pikanix env history` 查看所有试用，或用 `pikanix env history jq`、`pikanix env history ripgrep`、`pikanix env history yq-go` 筛选。最近创建的排在前面。任务状态、示例核验结果和各次声明的写入回执分开显示。这里不会展示目录、示例内容和 Store 路径。没有核验过的试用可按提示查看任务详情。
- 用 `pikanix env show 1` 回看示例输出、当时的 Store 路径和证据入口。如果已记录保存意图，还会逐项列出关联的声明任务、范围、记录时的位置和原始写入回执。这里只读历史，系统升级或垃圾回收后，原路径可能已失效。只想试用一次可以到此结束。
- 想在自己的项目里操作真实文件，可以复制输出中的整行 `nix --extra-experimental-features 'nix-command flakes' shell --offline '…'`，进入后运行 `jq`、`rg` 或 `yq`，用 `exit` 离开。特性开关只对这次 Nix 调用生效，无需编辑系统配置。**这是普通用户 Shell，程序可按用户权限访问文件和网络。** `--offline` 仅限制 Nix 获取依赖。
- 试用中断时用 `pikanix status` 和 `pikanix task show 1` 检查进度。如果某工具有写入回执未知且尚未关闭的声明，状态页会优先提示最近一项的试用和声明编号。如果权限不足，用 `pikanix status --all` 核对试用名单和手工操作偏好。确认权限和执行器可用后，对未开始的任务可用 `pikanix env resume 1` 从原任务继续。已经核验的只显示历史。丢失回执时按[受管恢复指引](../system/execution.md#授权与恢复)处理。后来确认工具仍在，不能证明先前示例执行成功。

## 选择保留范围

进入你拥有的声明目录。建议在配置仓库内使用一个专用目录，禁止组和其他用户写入。在交互终端中运行 `pikanix env keep 1`，先核对任务号和工具，再输入下表中的一个完整小写单词。直接回车或结束输入会退出。程序不推断范围，输入 `yes` 也不会选中任何范围。

| 范围 | 新建的文件示例（以 jq 为例） | 用途 |
| --- | --- | --- |
| `temporary` | 无 | 到此结束，保留试用记录，不创建新任务或文件，也不运行工具 |
| `project` | `pikanix.project.jq.json` | 项目开发环境 |
| `user` | `pikanix.user.jq.json` | 配置中指定的一个用户 |
| `system` | `pikanix.system.jq.json` | 管理员审阅后可纳入全机软件列表 |

yq-go 对应的文件名是 `pikanix.project.yq-go.json`、`pikanix.user.yq-go.json` 和 `pikanix.system.yq-go.json`。文件格式和内容规则相同，`tool` 为 `yq-go`，输出是固定 yq-go 的二进制路径。工具名和程序名不同，Shell 中运行的二进制是 `yq`。

选择后三项之一会预览当前目录中的新文件。要保存，请运行 `pikanix env keep 1 --apply`，重新选择范围，核对真实目录、文件名、完整内容和影响，再单独输入 `yes`。选择范围或已有试用授权都不能代替写入确认。

已确定范围时，可以在命令中直接指定 `project`、`user` 或 `system`。非交互预览必须明确指定 `--scope`，保存始终需要交互终端。

```sh
pikanix env keep 1 --scope project
pikanix env keep 1 --scope project --apply
```

第一条只预览。第二条重新展示差异并询问是否保存。列出选项、预览和写入前都会核对试用资格。运行系统与工具路径须与试用时一致，任务不能被暂停、移交或取消。如果后来在试用任务里追加了其他操作，仍可回看原示例，保存声明需要另行试用。等待输入期间若任务或权限发生变化，请重新核对试用记录。

每次批准只会保存一项新任务和一个新文件。文件含格式版本 1、范围、工具名及精确的二进制输出路径。程序不改已有 Nix 文件，不执行 Git、安装、配置档更新或激活。**如果项目已经接入下面的读取函数，下一次求值就可能包含新包。**

## 由配置采用声明

下例中的 `pikanix` 是受信任且锁定的 flake 输入，`pkgs` 应与试用时的包集和覆盖设置匹配。根据实际范围选用一个片段。只让配置读取受维护的目录，特别是全机配置应先由管理员审阅并接收文件。不要让特权求值直接追随任意用户可写目录。

项目 flake 可把声明目录设为 `flake.nix` 所在目录。

```nix
devShells.x86_64-linux.default = pkgs.mkShell {
  packages = pikanix.lib.environment {
    inherit pkgs;
    directory = ./.;
    scope = "project";
  };
};
```

个人或全机软件列表可在 NixOS 模块中引用。这里假定模块已取得 `pkgs` 和 `pikanix`，声明目录与模块文件同级。用户范围的目标账号由模块明确指定。

```nix
users.users.alice.packages = pikanix.lib.environment {
  inherit pkgs;
  directory = ./.;
  scope = "user";
};
```

```nix
environment.systemPackages = pikanix.lib.environment {
  inherit pkgs;
  directory = ./.;
  scope = "system";
};
```

- 使用 Git flake 时，先检查文件内容与 `git status`，按项目流程把新文件纳入版本控制。未跟踪的文件可能不会进入 flake 输入。PikaNix 不会自动暂存。
- [读取函数](../../nix/environment.nix)默认按范围只识别 jq 和 ripgrep 两个固定文件名，缺失时跳过。只有调用时显式传入 `includeYqGo = true`，才额外读取 `pikanix.<scope>.yq-go.json`；新增工具不会让旧配置在升级后自动选择新文件，旧调用方也无需提供 `pkgs.yq-go`。它逐字节比对规范 JSON 与所选包集的二进制输出，拒绝链接、额外字段、错误范围和过期路径，不导入目录中的其他 Nix 代码。
- 要采用 yq-go 声明，须在同一调用中显式开启。例如项目范围可写成 `packages = pikanix.lib.environment { inherit pkgs; directory = ./.; scope = "project"; includeYqGo = true; };`，其他范围在对应 `users.users` 或 `environment.systemPackages` 处同样传入。
- 试用、保存声明、显式读取和安装是四个分别的决定。试用名单只决定能否运行固定示例；`env keep` 只写一份声明文件，不改 Nix 配置；配置必须显式选择读取对应声明；最终是否安装或激活仍由原有 NixOS 流程和你的批准决定。
- 项目用经过审阅的 `nix develop` 进入环境。它可执行项目 Shell 钩子。个人和全机配置应独立预览、构建和批准，由管理员按原有 NixOS 流程应用。系统操作可配合[变更跟踪](../system/changes.md)。

### 包集升级后怎样更新声明

更新锁文件或覆盖包后，二进制输出可能改变。读取函数会拒绝旧声明。在原系统上重复试用，拿到的仍是旧包。如果同一份 NixOS 配置同时提供试用工具并读取受影响的声明，可以分两阶段处理。

1. **先让新版本可供试用。** 保留旧配置、原始文件、任务和回退路径。在独立的配置副本中，暂时让读取函数跳过受影响的文件，例如指定只含其余已审阅声明的目录。保留对应工具的试用名单。管理员检查软件列表差异，尤其要确认暂时移除该包的影响，再单独构建、批准并试用新系统。只构建不会改变用户执行器所使用的包集。
2. **再采用新声明。** 确认运行系统已使用新包集，在新系统上重新执行 `pikanix env try jq`、`pikanix env try ripgrep` 或 `pikanix env try yq-go`。用新任务号在独立目录预览并确认相同范围的声明。按配置仓库流程审阅新旧差异，替换受影响的文件并恢复读取，再单独评估和应用配置。不要改写旧任务或只替换其中的哈希。核验时仍在生成新声明的目录操作，复制到另一个目录的文件需要另外核对。

## 核对效果与恢复

即使原试用已经结束、权限变化或执行器离线，也可以在任意目录用 `pikanix env show 1` 找回关联记录。回看时不会检查声明文件或判断是否已采用配置。写入回执未知时，先核对原操作，避免再次写入。

在保存声明的原目录中运行以下命令。第一条随时可用，第二条适合在重新进入开发环境、开启新用户会话或应用系统配置后使用。

```sh
pikanix env reconcile --here
pikanix env verify --here
```

`--here` 只核对本地历史中关联到当前目录的声明，不扫描其他文件。若同名声明对应多个任务，即使旧任务已关闭，也只列出相关编号，继续核对其他文件。没有匹配记录、存在重名或任意一项未通过都会以非零状态退出。核对结果按文件逐项取得，目录或环境发生变化后应重新检查。

要看某一项的详细路径、目录改名情况和排查建议，把 `--here` 换成**声明任务号**。以下命令核对声明任务 2。

```sh
pikanix env reconcile 2
pikanix env verify 2
```

- **文件核对**先检查原目录的设备号与 inode，再分别报告历史写入回执和文件现状。文件可能匹配、已修改、缺失，或因所有者、链接、权限等无法核实。目录改名后仍能只读核对同一个目录，并显示迁移前后的位置。复制到另一目录、跨文件系统迁移或设备号变化无法证明是同一目录，此时检查停止。
- **可用性核对**还会列出预期路径和找到的第一个同名可执行文件，按解析后的路径比较，不运行该程序。项目和个人范围检查当前进程的 `PATH`，全机范围只查运行系统的 `sw/bin`。普通缺项、不可读目录和不可执行文件会跳过，遇到循环符号链接或除权限不足以外的 I/O 错误等无法判断优先级的情况会指出路径，标明未知并返回非零。即使声明已改动或写入回执丢失，仍会展示可核实的其他结果。路径匹配只能说明此时找到了对应工具，不能证明加载了哪份配置或谁安装了它。
- 两个命令都不改记录。回执缺失、文件不匹配或无法核实都会以非零状态退出。`env verify` 还要求可执行路径匹配。若另一版本优先，先检查输出的首个路径和当前环境，再重新进入已审阅的项目环境或开启新登录会话。
- **中断**时从 `pikanix status` 和 `pikanix env show 1` 找回记录。也可用 `pikanix task list` 和 `pikanix task show 2` 检查单项任务。程序先记录意图，使用同目录匿名临时文件发布，要求文件系统支持 `O_TMPFILE`。现有文件和符号链接不会被覆盖。回执丢失时，即使内容匹配，仍报告未知并以非零状态退出。原任务不会自动重试。确认实际效果后保留记录，必要时取消未决任务并重新审阅新的试用。
- **撤回**时先核对声明和后续改动，按版本管理流程单独撤回该文件，再重新评估或应用对应配置。取消任务不会删除文件、卸载软件或恢复应用数据。

保存试用相关记录前，按[版本与兼容](../reference/compat.md#任务格式)核对现有 CLI 是否支持对应格式。尤其是 yq-go 首次保存受管记录或声明时，旧客户端可能无法读取整个任务库。升级前按[备份与回退](./tasks.md#升级备份和回退)保留完整状态和未决作业，同步更新 CLI、模块和执行器。运行 `nix flake check` 可检查声明读取规则，用户权限、试用、写入与接续由[隔离来宾](../../nix/environment-test.nix)验证。
