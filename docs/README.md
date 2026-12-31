# PikaNix 文档

第一次使用时，在仓库根目录按[快速上手](../README.zh-CN.md#快速上手)构建 CLI。运行 `./target/debug/pikanix plan check --preview` 查看检查范围和许可，无需模型或执行器，也不会创建任务。

## 日常使用

| 我想做什么 | 从哪里开始 |
| --- | --- |
| 检查启动目标、失败服务和空间 | [系统诊断](./guide/diagnostics.md) · [解读结果](./guide/diagnostics.md#怎样读检查结果) |
| 接续未完成的检查或找回回执 | [检查组历史](./guide/diagnostics.md#回看同一组检查) · [任务与操作记录](./guide/tasks.md) |
| 编辑计划、交给 Pika 或复用一组步骤 | [计划与工作流](./guide/plans.md) · [保存常用检查](./guide/plans.md#保存一次常用检查) |
| 审阅外部工具的建议 | [第三方提案](./guide/proposals.md) · [可选的本地模型](./guide/plans.md#可选的本地模型排序) |
| 试用工具，决定是否保留 | [环境与声明](./guide/environments.md) · [核对实际效果](./guide/environments.md#核对效果与恢复) |

## 配置与系统变更

1. **配置权限。** 管理员[配置模块和执行器](./system/execution.md#模块配置)，按需开放[诊断范围](./guide/diagnostics.md#先配置允许范围)。用户可以查看[长期规则和逐项批准](./system/execution.md#长期规则与任务批准)。
2. **预览差异。** 先[比较声明或构建产物](./system/changes.md)，需要跟踪时在变更前[记录基线](./system/changes.md#变更前)。
3. **决定是否应用。** 管理员分别审批[临时切换运行系统](./system/activation.md)和[修改下次启动默认项](./system/boot.md)。两者默认关闭，均可能执行特权脚本。
4. **核验和恢复。** 原用户[核验变更后的实际状态](./system/changes.md#变更后)。需要回退时，管理员先[查找恢复目标](./system/activation.md#查找回退目标)，再单独批准。应用数据另行恢复。

**操作中断时**先查[受管操作回执](./system/execution.md#授权与恢复)、[临时切换记录](./system/activation.md#回退或核对中断)或[启动变更日志](./system/boot.md#中断后接手)。结果不明时不要重放。升级前按[迁移指南](./guide/tasks.md#升级备份和回退)备份。

## 开发与设计

从[架构草案 v0.8](./design/architecture.md)和[开发指引](../AGENTS.md)开始。已实现的范围见[路线图](../README.zh-CN.md#路线图)，构建和虚拟机测试见[参与贡献](../README.zh-CN.md#参与贡献)。

历史资料只用于追溯设计决策。可查阅 [P5 审核](./design/archive/p5-review.md)及架构草案 [v0.4](./design/archive/architecture-v0.4.md)、[v0.5](./design/archive/architecture-v0.5.md)、[v0.6](./design/archive/architecture-v0.6.md)、[v0.7](./design/archive/architecture-v0.7.md)。
