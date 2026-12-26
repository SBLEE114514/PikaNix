# 先试用，再决定是否保留

想在项目里用 jq 处理 JSON，可以先运行离线示例。满意后，再决定只用这一次、加入项目开发环境、供一个账号使用，还是交给管理员纳入全机配置。试用、保存声明和应用配置需要分别决定。这里的操作都能在关闭 AI 时使用。

## 先试一个工具

管理员在 [NixOS 模块](./managed-execution.md#模块配置)中分别填写允许试用的用户 UID。名单默认为空。示例允许 UID 1000 试用两项工具。

```nix
services.pikanix = {
  enable = true;
  tryJqUsers = [ 1000 ];
  tryRipgrepUsers = [ 1000 ];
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

执行器只运行固定的程序、参数和输入。试用沙箱以只读方式挂载工具依赖，不挂载项目或家目录，不连接外部网络。启用试用时用户执行器也使用独立的网络命名空间。Bubblewrap 通过 Netlink 设置隔离环境中的回环接口。沙箱无法建立时停止，不退回普通命令。试用未加入自动建议或只读诊断组。

后续示例假定试用任务为 **1**，声明任务为 **2**。请换成实际编号。

- 用 `pikanix env show 1` 回看示例输出、实际 Store 路径和证据入口。只想试用一次可以到此结束。
- 想在自己的项目里操作真实文件，可以自行执行输出中的 `nix shell --offline '…'` 完整命令，再运行 `jq` 或 `rg`。用 `exit` 离开。**这是普通用户 Shell，程序可按用户权限访问文件和网络。** `--offline` 仅限制 Nix 获取依赖。
- 遇到中断先看 `pikanix task show 1`。对未开始的任务，用 `pikanix env resume 1` 从原任务确认并继续。已经核验的只显示历史。丢失回执时按[受管恢复指引](./managed-execution.md#授权与恢复)处理。后来确认工具仍在，不能证明先前示例执行成功。

## 选择保留范围

进入你拥有的声明目录。建议在配置仓库内使用一个专用目录，禁止组和其他用户写入。命令仅处理当前目录，缺少 `--scope` 时停止。先看差异，再决定是否保存。

```sh
pikanix env keep 1 --scope project
pikanix env keep 1 --scope project --apply
```

第一条只预览。第二条重新展示真实目录、文件名、完整内容和影响，输入 `yes` 才写入。已有试用授权不能代替这次确认。该操作要求试用仍可用，运行系统与工具路径未变，任务未被暂停、移交或取消。

| 范围 | 为 jq 新建的文件 | 由受信任的配置显式使用 |
| --- | --- | --- |
| `project` | `pikanix.project.jq.json` | 项目开发环境 |
| `user` | `pikanix.user.jq.json` | 配置中指定的一个用户 |
| `system` | `pikanix.system.jq.json` | 全机软件列表 |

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
- [读取函数](../nix/environment.nix)按范围只识别 jq 和 ripgrep 两个固定文件名，缺失时跳过。它逐字节比对规范 JSON 与所选包集的二进制输出，拒绝链接、额外字段、错误范围和过期路径，不导入目录中的其他 Nix 代码。
- 更新锁文件或覆盖包后，如果输出路径变化，先保留原文件和记录，重新核对新版本并试用。在独立目录准备新声明，按配置仓库流程审阅替换。不要只修改旧记录里的哈希。
- 项目用经过审阅的 `nix develop` 进入环境。它可执行项目 Shell 钩子。个人和全机配置应独立预览、构建和批准，由管理员按原有 NixOS 流程应用。系统操作可配合[变更跟踪](./tracked-checks.md)。

## 核对效果与恢复

在保存声明的目录中运行。第一条随时可用，第二条适合在重新进入开发环境、开启新用户会话或应用系统配置后使用。

```sh
pikanix env reconcile 2
pikanix env verify 2
```

- **文件核对**会检查原目录的设备号与 inode、文件所有者、链接、权限、完整内容和原写入回执。目录改名后仍能只读核对同一个目录，并显示迁移前后的位置。复制到另一目录、跨文件系统迁移或设备号变化无法证明是同一目录。
- **可用性核对**还会比较第一个可执行的同名文件与试用输出。项目和个人范围检查当前进程的 `PATH`，全机范围只查运行系统的 `sw/bin`。不会运行找到的程序。路径匹配只能说明此时能找到对应工具，不能证明加载了哪份配置或谁安装了它。两个命令都不改记录。
- **中断**时先查看 `pikanix task list` 和 `pikanix task show 2`。程序先记录意图，使用同目录匿名临时文件发布，要求文件系统支持 `O_TMPFILE`。现有文件和符号链接不会被覆盖。回执丢失时，即使内容匹配，仍报告未知并以非零状态退出。原任务不会自动重试。确认实际效果后保留记录，必要时取消未决任务并重新审阅新的试用。
- **撤回**时先核对声明和后续改动，按版本管理流程单独撤回该文件，再重新评估或应用对应配置。取消任务不会删除文件、卸载软件或恢复应用数据。

首次保存试用规则、批准、执行记录或声明要求任务格式 v8。只读查询不会主动迁移旧数据，[升级和回退说明](./task-progress.md#升级备份和回退)介绍了如何保留并核对旧备份。运行 `nix flake check` 可检查声明读取规则。另用 `nix build .#environment-test --no-link -L` 在[隔离来宾](../nix/environment-test.nix)核验用户权限、试用、写入与接续。
