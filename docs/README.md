# PikaNix 文档

第一次使用时，在仓库根目录按[快速上手](../README.zh-CN.md#快速上手)构建 CLI。运行 `./target/debug/pikanix plan check --preview` 查看检查范围和许可，无需模型或执行器，也不会创建任务。

**本页是文档入口和权威地图。** 每个主题只在一处维护，其余页面链接过去。

## 权威分工

按问题查对应的页面。草案说明设计目标，历史资料保留各阶段的判断，当前可用范围、能力和兼容性分别以对应参考页为准。

| 页面 | 权威范围 | 不负责回答 |
| --- | --- | --- |
| [实现状态](./status.md) | 现在能用什么、什么还没做、验证依据 | 为什么这样设计 |
| [能力登记表](./reference/capabilities.md) | 十项能力的名称、版本、任务范围、效果、限制、模块选项 | 具体操作步骤 |
| [版本与兼容](./reference/compat.md) | 格式版本、协议版本、引入时间线、回退边界 | 怎么做某件事 |
| [JSON 输出与披露范围](./reference/json-output.md) | 公开目录、审阅结论和本地报告中的可见字段与脱敏边界 | 执行授权或外传许可 |
| [架构草案](./design/architecture.md) | 目标、原则、对象模型、取舍 | 某功能是否已实现 |
| [反例集](./design/anti-patterns.md) | 已经踩过的坑：错误做法、后果、正确做法 | 正常操作流程 |
| [坏案例](./design/bad-plans.md) | 具体错误输入、实际拦截点、复现用的测试名 | 设计原则 |
| [任务状态表](./reference/task-states.md) | 9 个任务状态、5 个操作状态、`blocked` 的判定顺序 | 历史沿革 |
| [架构决策记录](#架构决策记录) | 设计取舍、代价与重审条件 | 开发进度 |
| [回归索引](./design/regressions.md) | 可独立运行的历史反例与测试入口 | 完整测试清单 |
| [空间研究](./design/store-space-study.md) | P17 的实验与暂缓依据 | 可回收字节 |
| [进度记录](../PROGRESS.md)与[团队交接](./superpowers/specs/2027-01-01-dsh-next-design.md) | 当前复验与阶段交接 | 发布说明 |
| [最小验证清单](./design/minimal-checks.md) | 5 分钟能跑完的自检路径与字段对照 | 完整测试说明 |
| `guide/` | 用户视角的操作步骤 | 管理员配置 |
| `system/` | 管理员配置与系统级变更、恢复 | 用户日常步骤 |
| [AGENTS.md](../AGENTS.md) | 开发约束与变更验证矩阵 | 用户文档 |
| [`design/archive/`](./design/archive/) | 历史草案与历史审核 | 任何当前结论 |

## 按角色阅读

- **只想用 CLI 看这台机器。** [系统检查](./guide/diagnostics.md) → 需要跨重启时[预览与跟踪变更](./system/changes.md)。
- **管理员。** [模块配置](./system/execution.md#模块配置) → [长期规则](./system/execution.md#长期规则与任务批准) → 需要时[临时激活](./system/activation.md)或[启动项](./system/boot.md)。
- **写脚本或接入外部工具。** [JSON 输出与披露范围](./reference/json-output.md) · [检查摘要 JSON](./guide/diagnostics.md#本地脚本读取检查摘要) · [变更报告 JSON](./system/changes.md#用脚本回看一次变更) · [第三方提案](./guide/proposals.md)。
- **改代码或改文档。** [AGENTS.md](../AGENTS.md) → [架构草案](./design/architecture.md)第 1、2 节 → [实现状态](./status.md) → 本次改动涉及的指南与测试。

## 日常使用

| 我想做什么 | 从哪里开始 |
| --- | --- |
| 快速试用并查看恢复证据 | [英文快速演示](./guide/quick-demo.md) |
| 检查启动目标、失败服务和空间 | [系统检查](./guide/diagnostics.md) · [解读结果](./guide/diagnostics.md#怎样读检查结果) |
| 判断某项操作能不能用、要开哪个模块选项 | [能力登记表](./reference/capabilities.md) |
| 接续未完成的检查或找回回执 | [检查组历史](./guide/diagnostics.md#回看同一组检查) · [任务与操作记录](./guide/tasks.md) |
| 编辑计划、交给 Pika 或复用一组步骤 | [计划与工作流](./guide/plans.md) · [保存一次常用检查](./guide/plans.md#保存一次常用检查) |
| 审阅外部工具的建议 | [第三方提案](./guide/proposals.md) · [可选的本地模型](./guide/plans.md#可选的本地模型排序) |
| 试用工具，决定是否保留 | [环境与声明](./guide/environments.md) · [核对实际效果](./guide/environments.md#核对效果与恢复) |
| 对比上一次相同范围的检查 | [系统诊断](./guide/diagnostics.md#回看同一组检查) |
| 查看终端命中的程序和 Store 来源 | [环境与声明](./guide/environments.md#先看终端里的程序来自哪里) |
| 解释闭包为何包含某个输出 | [变更与说明](./system/changes.md#解释为什么包含某个输出) |
| 确认旧数据还能不能读、能不能回退 | [版本与兼容](./reference/compat.md) |

## 配置与系统变更

1. **配置权限。** 管理员[配置模块和执行器](./system/execution.md#模块配置)，按需开放[诊断范围](./guide/diagnostics.md#先配置允许范围)。用户可以查看[长期规则和逐项批准](./system/execution.md#长期规则与任务批准)。
2. **预览差异。** 先[比较声明或构建产物](./system/changes.md)，需要跟踪时在变更前[记录基线](./system/changes.md#变更前)。
3. **决定是否应用。** 管理员分别审批[临时切换运行系统](./system/activation.md)和[修改下次启动默认项](./system/boot.md)。两者默认关闭，均可能执行特权脚本。
4. **核验和恢复。** 原用户[核验变更后的实际状态](./system/changes.md#变更后)。需要回退时，管理员先[查找恢复目标](./system/activation.md#查找回退目标)，再单独批准。应用数据另行恢复。

**操作中断时**先查[受管操作回执](./system/execution.md#授权与恢复)、[临时切换记录](./system/activation.md#回退或核对中断)或[启动变更日志](./system/boot.md#中断后接手)。结果不明时不要重放。升级前按[迁移指南](./guide/tasks.md#升级备份和回退)备份。

## 开发与设计

从[AGENTS.md](../AGENTS.md)和[架构草案](./design/architecture.md)开始，再看[实现状态](./status.md)确认当前边界，[路线图](../README.zh-CN.md#路线图)只用于判断阶段顺序。构建和虚拟机测试见[参与贡献](../README.zh-CN.md#参与贡献)。本地自检见[最小验证清单](./design/minimal-checks.md)。

历史资料只用于追溯设计决策，不参与现行阅读路径，也不代表当前实现：[P5 审核](./design/archive/p5-review.md)、架构草案 [v0.4](./design/archive/architecture-v0.4.md)、[v0.5](./design/archive/architecture-v0.5.md)、[v0.6](./design/archive/architecture-v0.6.md)、[v0.7](./design/archive/architecture-v0.7.md)。其中的真实事故已改写为[反例](./design/anti-patterns.md)。

[第一次反思](./design/review-01.md)记录了无模型接手和文档检查曾遗漏的问题。[单项检查验收记录](./superpowers/plans/2026-12-31-single-check.md)保留了当时的独立复验。当前验证结果见[进度记录](../PROGRESS.md#本轮验证)。

## 架构决策记录

早期 ADR 根据历史走查、代码和测试追记现行设计，列出其他方案、代价和重审条件。追记只说明取舍依据，不推断当时谁审阅了哪些方案。将来改变决定时，保留原记录并链接新决定。

- [001 · 无模型时直接选择操作](./design/adr/001-intent.md)
- [002 · 计划确认与执行授权分开](./design/adr/002-authority.md)
- [003 · 回执丢失后保留未知](./design/adr/003-recovery.md)
- [0001 · 回执与核验分开记录](./adr/0001-receipt-vs-verification.md)
- [0002 · 授权在提交边界重新计算](./adr/0002-recheck-at-commit.md)
- [0003 · 失败服务与 GC 根观测的兼容性](./adr/0003-diagnostic-evidence.md)
- [0004 · 核对运行系统提供的程序与包声明](./adr/0004-program-origin.md)（提议中，待作者批准）

## 维护本页

1. 新增页面时，先在本页"权威分工"登记它的权威范围，再写内容。没有登记范围的页面视为草稿。
2. 状态写[实现状态](./status.md)，版本写[版本与兼容](./reference/compat.md)，能力写[能力登记表](./reference/capabilities.md)，踩过的坑写[反例集](./design/anti-patterns.md)。同一个事实不要在两页各写一遍。
3. 操作指南只写"现在怎么做"，不写"从某版本起"。需要历史时链接到兼容页。
4. 新增或改写章节标题后，检查指向该页锚点的链接是否仍然有效。
