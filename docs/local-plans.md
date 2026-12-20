# 可接手的本地计划

在 `0.1.0-dev.5` 中，Pika Agent 可以把已有任务整理为一份有序的 JSON 计划。它只按明确的任务范围匹配注册表。当前没有模型推理、自由文本解析或后台调度。生成和查看计划都不会派发操作、变更任务或批准权限。

## 用两个任务试一遍

在仓库根目录运行。示例在临时状态目录中创建任务，退出子 Shell 后不改变终端原有配置。无需模型、互联网或执行器。未安装 NixOS 策略时看到 `System: blocked or unavailable` 属于预期行为。

```sh
(
  set -eu
  umask 077
  export XDG_STATE_HOME="$(mktemp -d)"
  cargo build --locked
  p=./target/debug/pikanix
  read_id=$("$p" task create --agent pika --goal 核对运行系统 \
    --scope nixos:current-system --constraint 仅本机 --acceptance 路径已核验)
  build_id=$("$p" task create --agent pika --goal 核对构建环境 \
    --scope nix:probe --constraint 仅固定探针 --acceptance 派生和输出均已核验)
  draft="$XDG_STATE_HOME/plan.json"
  "$p" agent plan "$read_id" "$build_id" > "$draft"
  "$p" plan show "$draft"
  "$p" task revoke "$build_id" --after 0
  "$p" task handoff "$read_id" --after 0
  "$p" plan show "$draft"
  printf 'Plan saved in %s\n' "$draft"
)
```

第二次查看时，读取任务已由用户接手，交接序号为 1。构建任务已暂停，可按 `Resume` 提示恢复。两次查看使用同一文件。若要在示例结束后继续，请把 `XDG_STATE_HOME` 指向示例打印的文件所在目录。

## 编辑、批准和接续

1. 用 `task show` 核对目标和约束。只有明确指定给 `pika` 且范围唯一匹配已注册能力的任务才能由 Pika 生成步骤。读取当前系统和构建探针分别对应两个任务，各自授权。
2. 编辑文件中的 `steps` 数组，调整顺序或删减步骤。顺序用于审阅。删除步骤不会取消任务，暂停其中一项也不影响其他任务。请保留原文件并另存修改稿，避免用 Shell 重定向覆盖已有文件。
3. 运行 `pikanix plan show plan.json`。CLI 先校验全稿，再从同一份本地快照读取任务、规则和进度。文件不能声明自己已批准或已完成。任务移交后，用户仍可查看原计划。当前规划者和授权以任务和实时策略为准。
4. 按 `Check` 提示查看 [policy explain 的决策依据](./managed-execution.md)。需要询问时由用户逐个任务批准。重新查看计划，符合条件时会出现供用户核对的 `Next` 命令。执行器仍会独立核验。请勿把预览输出直接交给 Shell。
5. 收到回执后再次查看。未决作业先查原编号，移交后只建议只读核对。已核验的结果进入人工验收。手工记录单独展示，不能用它替代受管执行证据。暂停、取消和恢复沿用[任务命令](./task-progress.md)。

## 文件边界与兼容性

计划格式独立编号为 `schema: 1`。文件只保存所有者 UID 和各步的任务编号、能力名、版本、资源。任务编号仅在原状态目录中有意义，请在原账号和原状态目录使用。UID 与编号不能证明文件来源。不要把文件交给其他客户端或模型，除非已经允许披露其中的任务引用。

每份草稿包含 1 至 128 个不同任务，文件上限为 64 KiB。只读取普通文件，拒绝符号链接、未知字段、重复键、版本不符、越界资源和不存在的任务。手工更改能力或资源不能扩大任务范围。输入损坏时保留原稿，重新生成或修复副本。

本版沿用任务存储 v1 至 v5 和执行协议 2。旧 CLI 可继续按其支持的版本管理任务，旧版没有计划命令。回退时保留单独的 JSON 文件即可，重新打开计划不会重做历史操作。未来 ISO 选项和第三方 Agent 协作约束见[架构 v0.6](../Agent-native-NixOS-v0.6.md)。
