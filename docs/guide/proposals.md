# 审阅第三方 Agent 的建议

[文档索引](../README.md)

用户可以在本地审阅外部工具生成的 JSON 提案。第三方只需要知道公开的能力名和版本。PikaNix 根据本机内置的定义展示效果、范围、约束和验收条件。即使已有长期允许规则，审阅也不会建立任务或派发操作。

## 只接受查看系统的建议

下面的例子不需要模型、网络、任务目录或执行器。在安装了 CLI 的终端运行，或在仓库里先运行 `cargo build --locked` 并将 `pikanix` 换为 `./target/debug/pikanix`。

```sh
printf '%s\n' '{"protocol":1,"operations":["nixos.current-system@1"]}' |
  pikanix proposal review --only nixos.current-system@1
```

输出标为 `Untrusted external proposal`。用户会看到该操作只核验正在运行的 NixOS 系统在 Store 中的路径。若建议里夹带构建探针，下面的命令会失败，标准输出为空。

```sh
printf '%s\n' '{"protocol":1,"operations":["nixos.current-system@1","nix.build-probe@1"]}' |
  pikanix proposal review --only nixos.current-system@1
```

`--only` 由本地用户指定，限定本次审阅可接受的能力和版本，允许子集。省略时仅接受当前系统路径核对。开发探针只在 `proposal catalog --include-probe` 中列出。审阅旧提案时须显式用 `--only` 列出 `nix.build-probe@1` 和其他允许的版本。该参数不会修改长期规则或批准任务，也不会限制外部程序自身的权限。

## 用脚本读取审阅结论

在 `proposal review` 后加 `--json`，仍按同一个 `--only` 范围审阅整份提案。下面的命令使用默认范围。

```sh
printf '%s\n' '{"protocol":1,"operations":["nixos.current-system@1"]}' |
  pikanix proposal review --json
```

```json
{"accepted":true,"capabilities":[{"capability":"nixos.current-system","version":"1"}],"kind":"proposal_review","reason":"within_selection","schema":1}
```

审阅接受时退出码为 0。拒绝时退出码为 1，标准输出仍有一个对象。例如在上例中追加 `nix.build-probe@1`，就会得到以下结论。

```json
{"accepted":false,"capabilities":[],"kind":"proposal_review","reason":"outside_selection","schema":1}
```

脚本应先核对 [`kind` 和 `schema`](../reference/compat.md#当前格式与协议)，再读布尔值 `accepted` 和原因码。参数语法错误时退出码为 2，不输出审阅对象。输出失败或缺少完整对象时也没有可用结论。接受只表明提案符合本次审阅条件，不创建任务、不批准、不执行。

| `reason` | 含义 |
| --- | --- |
| `within_selection` | 整份接受。`capabilities` 按提案顺序列出本机匹配的 `capability` 和字符串 `version`。 |
| `invalid_selection` | 本机指定的 `--only` 列表无效，在读取提案前拒绝。 |
| `read_failed`、`too_large` | 标准输入读取失败或超过字节上限。 |
| `invalid_object`、`unsupported_protocol` | 对象格式不合要求，或协议版本不受支持。 |
| `invalid_operations` | 列表为空、重复、缺少版本或不匹配公开目录。 |
| `outside_selection` | 提案中有公开操作超出本次审阅范围。 |

拒绝时 `capabilities` 始终为空，不返回部分匹配项。结论不回显提案原文、解析错误、任务编号、路径、服务名或回执正文。

## 允许建议只读诊断

可用 `pikanix proposal catalog --include-diagnostics` 向客户端列出系统代际、失败的系统服务和磁盘空间。默认目录和默认审阅范围仍只有当前系统路径。下面只允许两项诊断。

```sh
printf '%s\n' '{"protocol":1,"operations":["nixos.system-generations@1","nix.store-space@1"]}' |
  pikanix proposal review --only nixos.system-generations@1 nix.store-space@1
```

纯只读提案通过审阅后，人读模式按建议顺序用本机定义生成 `pikanix plan check --reuse` 命令。只有手动运行这条命令时才会查找[匹配的未完成检查](./diagnostics.md#采纳只读建议)。无匹配时先确认是否新建，执行前仍逐项核对授权。旧客户端请按其目录选择版本。

## 为客户端生成提案

运行 `pikanix proposal catalog` 获取协议版本和静态能力目录。每项包括 `pin`、`resource` 和 `effect`，不包含用户编号、真实 Store 路径、任务、会话、策略或当前可用性。用户可以事先复制这份公开目录，客户端无需访问 PikaNix 的状态目录或执行器。

下面用一段可检查的 Python 代码模拟外部客户端。它从目录选取明确支持的版本，缺失时停止。输入只有公开目录，输出只有提案。

```sh
pikanix proposal catalog |
  python3 -c '
import json, sys
catalog = json.load(sys.stdin)
wanted = "nixos.current-system@1"
if catalog["protocol"] != 1 or wanted not in [c["pin"] for c in catalog["capabilities"]]:
    sys.exit("unsupported catalog")
print(json.dumps({"protocol": 1, "operations": [wanted]}))
' | pikanix proposal review --only nixos.current-system@1
```

协议 1 从标准输入读取一个 UTF-8 JSON 对象，到文件结束为止。总大小含空白和换行不超过 4096 字节。可用 `pikanix proposal review < suggestion.json` 审阅已保存的文件。

| 字段 | 规则 |
| --- | --- |
| `protocol` | 整数 1。独立于本地计划格式和执行器协议。 |
| `operations` | 按建议顺序列出 1 至 5 个不同的 `能力名@版本` 字符串，须逐项匹配公开目录和本次审阅范围。最多四项只读操作和一项开发探针。 |

其他字段、重复键、未知版本、越界能力、空列表和尾随对象都会导致整份提案被拒绝。提案无法指定任务、规划者、资源路径、命令、批准或回执。审阅失败时保留原文件，修正后重新审阅。旧 CLI 可以忽略独立的提案文件，任务数据无需迁移。

## 由用户决定是否采纳

- **新工作**。核对后手动选择能力。例如，运行 `pikanix plan create nixos.current-system@1` 会创建一个手工管理的新任务并输出本地计划。加 `--agent pika` 才指定 Pika。请将计划保存到新文件，按[计划指南](./plans.md)单独确认和授权。不要将外部内容拼接成 Shell 命令。
- **已有工作**。沿用原任务编号和可编辑的本地计划，先看进度与回执。审阅不会自动匹配已有任务、移交任务、修改默认 Agent 或替用户重试。不要为同一工作重复建任务。
- **信任范围**。提案不证明发送者身份。这里仅支持手动交换数据，没有安装、启动、登录或隔离第三方客户端。普通程序可能自行联网，同一 UID 的程序仍能利用该账号已有的文件和进程权限。不要向未获准的客户端发送本地计划、任务内容、日志或凭据。受管接入和外传控制见[架构 v0.8](../design/architecture.md)。
