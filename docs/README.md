# PikaNix 文档

第一次使用时，在仓库根目录按[快速上手](../README.zh-CN.md#快速上手)构建 CLI。运行 `./target/debug/pikanix plan check --preview` 查看检查范围和许可，无需模型或执行器，也不会创建任务。

**本页是文档入口和权威地图。** 每个主题只在一处维护，其余页面链接过去。

## 权威分工

读之前先确认这一页管什么。同一问题在多页出现时，按"实现状态、能力登记、版本与兼容 > 架构草案 > 历史资料"的顺序取用，不要在两页之间折中。

| 页面 | 权威范围 | 不负责回答 |
| --- | --- | --- |
| [实现状态](./status.md) | 现在能用什么、什么还没做、验证依据 | 为什么这样设计 |
| [能力登记表](./reference/capabilities.md) | 九项能力的名称、版本、任务范围、效果、限制、模块选项 | 具体操作步骤 |
| [版本与兼容](./reference/compat.md) | 格式版本、协议版本、引入时间线、回退边界 | 怎么做某件事 |
| [架构草案](./design/architecture.md) | 目标、原则、对象模型、取舍 | 某功能是否已实现 |
| [反例集](./design/anti-patterns.md) | 已经踩过的坑：错误做法、后果、正确做法 | 正常操作流程 |
| [坏案例](./design/bad-plans.md) | 具体错误输入、实际拦截点、复现用的测试名 | 设计原则 |
| [任务状态表](./reference/task-states.md) | 9 个任务状态、5 个操作状态、`blocked` 的判定顺序 | 历史沿革 |
| [决策记录](./adr/) | 有双向依据的关键决定及其代价 | 待定问题 |
| [最小验证清单](./design/minimal-checks.md) | 5 分钟能跑完的自检路径与字段对照 | 完整测试说明 |
| `guide/` | 用户视角的操作步骤 | 管理员配置 |
| `system/` | 管理员配置与系统级变更、恢复 | 用户日常步骤 |
| [AGENTS.md](../AGENTS.md) | 开发约束与变更验证矩阵 | 用户文档 |
| [`design/archive/`](./design/archive/) | 历史草案与历史审核 | 任何当前结论 |

## 按角色阅读

- **只想用 CLI 看这台机器。** [系统检查](./guide/diagnostics.md) → 需要跨重启时[预览与跟踪变更](./system/changes.md)。
- **管理员。** [模块配置](./system/execution.md#模块配置) → [长期规则](./system/execution.md#长期规则与任务批准) → 需要时[临时激活](./system/activation.md)或[启动项](./system/boot.md)。
- **写脚本或接入外部工具。** [检查摘要 JSON](./guide/diagnostics.md#本地脚本读取检查摘要) · [变更报告 JSON](./system/changes.md#用脚本回看一次变更) · [第三方提案](./guide/proposals.md)。
- **改代码或改文档。** [AGENTS.md](../AGENTS.md) → [架构草案](./design/architecture.md)第 1、2 节 → [实现状态](./status.md) → 本次改动涉及的指南与测试。

## 日常使用

| 我想做什么 | 从哪里开始 |
| --- | --- |
| 检查启动目标、失败服务和空间 | [系统检查](./guide/diagnostics.md) · [解读结果](./guide/diagnostics.md#怎样读检查结果) |
| 判断某项操作能不能用、要开哪个模块选项 | [能力登记表](./reference/capabilities.md) |
| 接续未完成的检查或找回回执 | [检查组历史](./guide/diagnostics.md#回看同一组检查) · [任务与操作记录](./guide/tasks.md) |
| 编辑计划、交给 Pika 或复用一组步骤 | [计划与工作流](./guide/plans.md) · [保存一次常用检查](./guide/plans.md#保存一次常用检查) |
| 审阅外部工具的建议 | [第三方提案](./guide/proposals.md) · [可选的本地模型](./guide/plans.md#可选的本地模型排序) |
| 试用工具，决定是否保留 | [环境与声明](./guide/environments.md) · [核对实际效果](./guide/environments.md#核对效果与恢复) |
| 确认旧数据还能不能读、能不能回退 | [版本与兼容](./reference/compat.md) |

## 配置与系统变更

1. **配置权限。** 管理员[配置模块和执行器](./system/execution.md#模块配置)，按需开放[诊断范围](./guide/diagnostics.md#先配置允许范围)。用户可以查看[长期规则和逐项批准](./system/execution.md#长期规则与任务批准)。
2. **预览差异。** 先[比较声明或构建产物](./system/changes.md)，需要跟踪时在变更前[记录基线](./system/changes.md#变更前)。
3. **决定是否应用。** 管理员分别审批[临时切换运行系统](./system/activation.md)和[修改下次启动默认项](./system/boot.md)。两者默认关闭，均可能执行特权脚本。
4. **核验和恢复。** 原用户[核验变更后的实际状态](./system/changes.md#变更后)。需要回退时，管理员先[查找恢复目标](./system/activation.md#查找回退目标)，再单独批准。应用数据另行恢复。

**操作中断时**先查[受管操作回执](./system/execution.md#授权与恢复)、[临时切换记录](./system/activation.md#回退或核对中断)或[启动变更日志](./system/boot.md#中断后接手)。结果不明时不要重放。升级前按[迁移指南](./guide/tasks.md#升级备份和回退)备份。

## 开发与设计

从[AGENTS.md](../AGENTS.md)和[架构草案](./design/architecture.md)开始，再看[实现状态](./status.md)确认当前边界，[路线图](../README.zh-CN.md#路线图)只用于判断阶段顺序。构建和虚拟机测试见[参与贡献](../README.zh-CN.md#参与贡献)。会话之间的进度锚点见 [PROGRESS.md](../PROGRESS.md)。

历史资料只用于追溯设计决策，不参与现行阅读路径，也不代表当前实现：[P5 审核](./design/archive/p5-review.md)、架构草案 [v0.4](./design/archive/architecture-v0.4.md)、[v0.5](./design/archive/architecture-v0.5.md)、[v0.6](./design/archive/architecture-v0.6.md)、[v0.7](./design/archive/architecture-v0.7.md)。其中的真实事故已改写为[反例](./design/anti-patterns.md)。

## 维护本页

1. 新增页面时，先在本页"权威分工"登记它的权威范围，再写内容。没有登记范围的页面视为草稿。
2. 状态写[实现状态](./status.md)，版本写[版本与兼容](./reference/compat.md)，能力写[能力登记表](./reference/capabilities.md)，踩过的坑写[反例集](./design/anti-patterns.md)。同一个事实不要在两页各写一遍。
3. 操作指南只写"现在怎么做"，不写"从某版本起"。需要历史时链接到兼容页。
4. 新增或改写章节标题后，检查指向该页锚点的链接是否仍然有效。
