# JSON 输出与披露范围

[文档索引](../README.md) · [格式与协议](./compat.md#当前格式与协议)

外部工具只需要生成建议时，给它选定的公开目录即可。若还要反馈建议能否通过审阅，可交给它本次审阅的结论。**检查与变更摘要默认留在本机**，即使已经省略原始证据，分享前仍须单独确认接收方和允许披露的字段。以下命令将 JSON 写到标准输出，不主动发送数据。

## 按接收方选择输出

| 输出 | 包含的字段 | 交给谁 |
| --- | --- | --- |
| [`proposal catalog`](../guide/proposals.md#为客户端生成提案) | `protocol` 和 `capabilities[]` 中的 `pin`、`resource`、`effect`，取自内置定义。 | 可提供给生成建议的客户端。按需选择目录范围，目录不说明本机权限或可用性。 |
| [`proposal review --json`](../guide/proposals.md#用脚本读取审阅结论) | `kind`、`schema`、`accepted`、固定的 `reason` 和 `capabilities[]`。整份通过时只列 `capability` 与 `version`，拒绝时列表为空。 | 可向获准接收结论的客户端反馈。没有任务编号、原始输入、解析错误或许可记录，接受也不批准执行。 |
| [`plan report --last --json` 或 `--check N --json`](../guide/diagnostics.md#本地脚本读取检查摘要) | `saved_check` 保留组号 `check`、跟踪信息 `tracking`（普通组为 `null`，跟踪组含 `phase`、`baseline`）、`mixed_running_systems`、进度计数 `progress` 和有序的 `steps[]`。每步含 `task`、`capability`、`version`、`progress`、`finding`。 | 供本地脚本读取。组号、任务号、跟踪阶段、基线组号和诊断结果能关联本地活动。 |
| [`plan report --change N --json`](../system/changes.md#用脚本回看一次变更) | `saved_change` 保留基线组号 `baseline` 和 `observations[]`。每项含报告内启动序号 `boot`、完整单组摘要 `report`、与候选的比较 `matches_candidate`、与基线及上次后续核验的比较，以及服务观测是否来自同一系统。 | 同样仅供本地脚本读取。嵌套的 `report` 也含任务号。启动序号仅在本份报告内有效。 |

## 两类报告的脱敏边界

| 仍可从 `finding` 得知 | 始终省略 |
| --- | --- |
| 运行路径是否已核验，启动时系统、配置档和可见引导候选与运行系统的关系，候选来源 | Store 路径、代际编号、真实启动 ID、配置修订和锁文件摘要 |
| 失败服务总数和未列出数，关键服务各已观测状态的计数 | 单元名、逐项退出结果、重启次数、主进程退出时间、进程参数、日志和配置内容 |
| 根文件系统与 Store 所在文件系统各自是否低于 10% 可用空间 | 实际容量、可用字节数、Store 占用估算、GC 根计数和可回收量 |

两类报告都省略任务原文、操作编号、产物引用、回执正文、策略、批准记录和凭据。例如，对方只获准接收失败服务总数时，先在本机确认 `finding.kind` 为 `failed_services`，只取 `total`。不要连同整个步骤、任务号或原始回执一起发送。

## 读取时保留未知

- 只解析完整的 stdout 对象，按上方链接核对 `protocol` 或 `kind` 与 `schema`。人读输出、stderr 和错误回溯可能含本地信息，应分开处理。拒绝的提案有结论并退出 1，报告读取失败则没有可用摘要。
- 报告退出 0 只表示读到记录。`verified` 仍可能发现故障或只有 `legacy_text`。`null` 表示未知或不适用，不能当成零、正常或匹配。有效运行路径少于两条时，`mixed_running_systems` 为 `null`。缺失的跟进观测会中断相邻比较。
- 摘要不能作为计划、授权或完成证明。系统匹配也无法证明下次启动或应用健康。
