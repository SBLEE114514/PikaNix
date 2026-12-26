# 任务进度与恢复

本页介绍 P1 起支持的手工记录。通过 `action begin` 创建操作时，回执和核验依据由当前用户填写。CLI 检查记录之间是否一致，无法证明外部作业确实运行过。这组命令不会调用 Nix、启动 Shell、上传数据或签发权限。

使用 `capability run` 时，回执由本地执行器记录。查看 `action show` 的 `Source` 区分来源。受管操作需要按[执行与恢复指南](./managed-execution.md)核对，手工命令不能给它补回执、补产物或重试。

## 从回执丢失处继续

在仓库根目录运行以下示例。示例使用临时目录和虚构作业编号。请在同一个终端中依次运行各段，用完后可以关闭该终端。正式使用时沿用自己的状态目录。

```sh
cargo build --locked
p=./target/debug/pikanix
XDG_STATE_HOME=$(mktemp -d)
export XDG_STATE_HOME
id=$("$p" task create --goal "构建当前项目" --scope "./" \
  --constraint "源码留在本机" --acceptance "构建完成且测试通过")
"$p" action begin "$id" build --capability project.build --capability-version 1 --baseline rev-42
"$p" action receipt "$id" build --attempt 1 --outcome unknown --evidence timeout-17
"$p" task show "$id"
"$p" action show "$id" build
```

此时任务为 `NeedsReview`。先查询原作业。若能确认作业已成功，按原编号补录核验结果，接着执行 `task complete`。如果仍然无法确定，保留待核实状态。仅仅找到一个文件不足以证明成功。

下面演示另一条路径。假设原执行系统的队列记录证明第一次作业从未启动，可以在同一个操作下记录第二次尝试。

```sh
"$p" action verify "$id" build --attempt 1 --outcome not-run --evidence queue-check-17
"$p" action retry "$id" build --after 1
"$p" action receipt "$id" build --attempt 2 --outcome succeeded --evidence job-18
"$p" artifact add "$id" report --action build --attempt 2 --version 1 \
  --reference report-18 --retain-until 2000000000
"$p" action verify "$id" build --attempt 2 --outcome succeeded --evidence tests-18
"$p" action show "$id" build
"$p" artifact show "$id" report
"$p" task complete "$id" --through build --evidence acceptance-18
"$p" task list
```

最后应看到 `Completed`。第一次尝试的超时回执和队列核对结果仍可查询，报告归属第二次尝试。实际使用中，证据字段应填写非敏感的作业编号或核验记录引用。命令行参数可能进入终端历史和进程列表。

## 对比两次已保存的检查

例如，更新前后分别运行过一次[系统检查](./diagnostics.md)。从两份报告的 `Evidence` 行找到失败服务的任务编号。假设前一次是 2，后一次是 5，运行 `pikanix action compare 2 5`。这两个参数是**任务编号**，顺序由你指定。命令只读本地记录，无需模型或在线执行器，不会重新检查、授权或修复系统。

| 两次检查的内容 | 可以得出的结论 |
| --- | --- |
| 失败的系统服务 | `New failure` 表示后一次失败名单新增的单元。`No longer listed` 表示后一次不在名单中，仍需核对是否已恢复。名单不完整时，无法确认的变化显示 `Unknown before` 或 `Unknown after`。括号中是各次检查随后查到的详情，可能与首次列举时不同。 |
| 关键系统服务 | 按单元名逐项对比。`outside selection` 表示未在该次名单中，`unknown` 表示纳入检查但未可靠读到状态。 |
| 系统代际 | 分别比较运行系统、实际启动系统、系统配置档、代际编号和启动候选。候选来源改变也会标出。下次实际启动结果保持未知。 |
| 当前系统路径 | 对比两次核验的运行系统路径。路径相同也可能经历过重启。 |
| 磁盘与 Store | 对照两个路径的总量、可用字节数、低空间提示和 Store 占用估算。路径可能共用文件系统，挂载点也可能变更。不能推算可回收量。 |

双方必须是同一能力、同一版本的两条不同的受管只读核验记录。一个任务有多个受管操作时，按需加 `--before-action` 或 `--after-action` 指定原操作编号，例如 `pikanix action compare 2 5 --before-action inspect --after-action services`。旧版纯文字诊断只能用 `action show` 回看。对比只描述记录之间的差别，不能证明更新导致故障，也不能预告尚未执行的配置变更。

## 记录规则

- `task create` 每次都会创建新任务。目标、范围、至少一条约束和验收条件必须填写。多条约束可重复使用 `--constraint`。
- 操作编号、产物编号由用户指定，各自在任务内唯一。操作的能力名、能力版本和输入基线固定。尝试从 1 开始编号。重复提交相同的操作意图、回执、核验、产物、重试或结束记录不会重复写入。相同编号下的冲突记录会被拒绝。
- 每个任务按顺序记录操作。上一步核验成功后才能开始下一步。写入操作记录的命令输出操作编号、对应尝试序号和该次状态。用 `task show` 查询整个任务，用 `action show` 核对全部尝试。
- 回执的结果可为 `succeeded`、`failed`、`not-run` 或 `unknown`。核验必须给出确定结果，可以否决成功回执，也可以查清未知结果。已知失败不能改成未执行。
- `artifact add` 仅保存归属任务、操作、尝试序号、版本、引用、仅所有者可见的范围和保留截止时间（Unix 秒）。同一次尝试可以有多个产物。引用不会被打开，保留期限暂不触发删除。查看元数据不授予内容读取权或外传权。

| 任务状态 | 下一步 |
| --- | --- |
| `Created` | 用 `action begin` 记录意图。 |
| `InProgress` | 等待回执。先查原作业，不能据此推断作业正在运行。 |
| `NeedsReview` | 手工操作用 `action verify` 记录结果。受管操作先检查原作业，再按 `task show` 提示交接和核对。 |
| `Paused` | 已撤销当前执行资格。用 `task resume TASK --after N` 恢复任务，或取消。 |
| `Retryable` | 已确认未执行。用 `action retry --after N` 登记下一次尝试，保留原操作编号。 |
| `Failed` | 核对已发生的影响。失败可能伴随部分生效，不能直接重试。 |
| `ReadyForAcceptance` | 可记录下一步，或对照验收条件后用 `task complete TASK --through ACTION --evidence NOTE` 结束。 |
| `Completed`、`Cancelled` | 记录已封存，可查询历史。 |

验收时，`--through` 指定你已核对的最后一个操作编号。如果另一终端先追加了新操作，旧验收请求会被拒绝，请先重新查看任务。

用 `task cancel TASK` 取消未结束的任务。取消会阻止新的进度写入，保留已记录的效果与待核实项。用户仍需单独处理外部作业和恢复工作。

## 会话与任务移交

在仓库根目录运行。示例使用新的临时目录，不需要模型、网络或执行器。任务只登记目标和归属。

```sh
cargo build --locked
(
  set -e
  XDG_STATE_HOME=$(mktemp -d)
  export XDG_STATE_HOME
  p=./target/debug/pikanix
  "$p" agent list
  "$p" agent show pika
  sid=$("$p" session create)
  id=$("$p" task create --agent pika --session "$sid" --goal "查看当前系统" \
    --scope nixos:current-system --constraint "仅本机" --acceptance "核对运行路径")
  "$p" session close "$sid"
  "$p" session show "$sid"
  "$p" task handoff "$id" --after 0
  "$p" session reopen "$sid"
  "$p" task handoff "$id" --to pika --after 1
  "$p" task show "$id"
)
```

- `pika` 是唯一内置的规划身份。省略 `--agent` 的任务由用户手工管理。`Agent` 表示规划归属，`Executor` 表示具体操作的执行实例。默认不启用推理。可在[生成计划](./local-plans.md)时单次指定本地模型。
- `--session` 可独立使用。一个会话可关联多个任务。用 `session list` 查找编号，用 `session show` 查看关联任务。会话只记录所有者、编号和开关状态，不保存对话正文。关闭后不能关联新任务，已有任务仍可独立推进。重复关闭或重开保持原状态。
- 不带 `--to` 的移交将规划交还用户。再次指定同一 Agent 也会更新序号并冻结旧执行资格。移交不改变会话、任务范围、操作或产物编号。先核对原作业，再按 `task show` 提示[只读核对](./managed-execution.md)。会话和 Agent 标识都不授予权限。

## 升级、备份和回退

默认文件为 `$XDG_STATE_HOME/pikanix/tasks.json`。环境变量未设置或使用相对路径时，使用 `$HOME/.local/state/pikanix/tasks.json`。目录和文件必须属于当前用户，且不能向组或其他用户开放。目录锁协调多个 CLI 进程。请勿同时用文本编辑器修改状态文件，外部程序可能绕过锁。

从 `0.1.0-dev.11` 起，新诊断和重启观测在操作的 `execution.facts.v1` 保存结构化结果。容量和占用字节数使用十进制字符串，避免超出 JSON 数值范围。核验与产物引用绑定任务、操作及基线。重启结果未知时只留当前观测，不生成成功产物。[原有 v5 文字报告](../tests/fixtures/tasks-v5-diagnostic.json)可直接查看，不改写为事实，也不重跑操作。未知事实版本、类型不符或引用不一致会阻止写入。

**升级前**先停止写入和执行器，另存整个私有状态目录，再同步更新 CLI 和执行器。仅增加结构化观测不会触发外层升级备份。旧版遇到新增字段会拒绝读取。回退时完整保留新版记录，在独立状态目录用旧版核对升级前的副本。切勿删除字段或用旧副本直接覆盖现状。中断后先用新版核对任务和外部效果，再决定如何继续。

1. 只读查询保留 [v1](../tests/fixtures/tasks-v1.json)、[v2](../tests/fixtures/tasks-v2.json)、[v3](../tests/fixtures/tasks-v3.json) 和 [v4](../tests/fixtures/tasks-v4.json) 文件。v1 到 v3 的任务没有规划 Agent 或会话关联。新建手工任务最低需要 v2，交接、撤销和受管操作最低需要 v3。首次创建会话或指定 Agent 时升级到 v4。此后不会自动降级。
2. v4 把会话集合（独立格式版本 1）与任务一起原子保存。任务只引用本用户的会话。遇到未知 Agent、无效引用、未知版本或不一致记录会停止写入。升级前请先核对在途作业，同步更新 CLI 和执行器。旧执行器无法提交 v4 记录，丢失回执时先核对，禁止直接重放。
3. 首次保存[长期规则或任务批准](./managed-execution.md)时升级到 v5。用户策略采用独立格式 1，与任务和会话一起提交。v1 到 v4 均按无规则、无批准读取，受管调用默认询问，已有操作和回执保持原样。删除全部规则也不会降级。未知决定、能力版本与资源不符、批准与任务不符都会阻止读写。
4. 从 `0.1.0-dev.12` 起，首次用 `plan check` 创建检查组时写入 v6。组号、任务编号、能力名和版本与新任务一起原子保存。历史查询不会触发迁移，旧任务不会根据相邻编号或目标文字自动分组。组号不能授予权限。中断后先查看 `plan history`，用 `plan resume` 接续原任务。
5. 从 `0.1.0-dev.14` 起，首次使用 [plan track](./tracked-checks.md) 才要求 v7。记录候选、启动标识与检查组关系，供核验和恢复复查接续。普通检查仍可写 v6。管理员的[主机日志](./activation.md)独立使用格式 1。从 `0.1.0-dev.16` 起，首次保存[启动变更](./boot.md#日志与兼容)或按新交接序号准备回退时使用主机日志格式 2。停止或恢复用户任务不会改变主机日志。
6. 从 `0.1.0-dev.15` 起，保存试用规则、任务批准、受管试用结果或[环境声明](./environments.md)时要求 v8。声明文件独立使用格式 1。任务和声明双向关联，旧版手工记录即使同名也不会变成声明。中断后在原声明目录使用 `env reconcile` 检查文件与写入回执，不能手工补写成功。
7. 从 `0.1.0-dev.17` 起，首次保存[关键服务](./diagnostics.md#检查指定的关键服务)的规则、任务批准、受管操作或检查组时要求 v9。读取旧记录不会补录服务状态。普通任务沿用原有格式条件。
8. 升级前逐字节备份原文件，文件名按原版本从 `tasks.v1.json.bak` 到 `tasks.v8.json.bak`。直接从 v3 升到 v6 只产生 v3 备份。升级不派发作业。中断后只复用与原文件完全一致的备份，下次普通写入至少升级一个版本。备份冲突或主文件缺失但备份仍在时停止写入。命令中断后先查 `session list` 或 `task list`，不要直接重复创建。
9. `0.1.0-dev.16` 及更早版本不能读取 v9，`0.1.0-dev.14` 及更早版本不能读取 v8，`0.1.0-dev.13` 及更早版本不能读取 v7，`0.1.0-dev.11` 及更早版本不能读取 v6，`0.1.0-dev.3` 及更早版本不能读取 v5，`0.1.0-dev.2` 及更早版本不能读取 v4。回退前停止写入和执行器，完整保留当前记录和所有备份。在独立目录用对应旧版检查备份。以下示例中，`state_dir` 指向原来的 `pikanix` 目录，`p0` 指向 P0 可执行文件。检查 v2 至 v8 时替换两处备份文件名并选用支持该格式的旧程序。

```sh
(
  set -e
  review=$(mktemp -d)
  mkdir -m 700 "$review/pikanix"
  install -m 600 "$state_dir/tasks.v1.json.bak" "$review/pikanix/tasks.json"
  cmp "$state_dir/tasks.v1.json.bak" "$review/pikanix/tasks.json"
  XDG_STATE_HOME="$review" "$p0" task list
)
```

旧备份只包含升级前的记录，可能缺少后来发生的撤销、交接或外部效果。保留新版本中的记录，优先使用兼容版本向前修复。不要用旧备份覆盖当前数据，也不要通过重做历史操作恢复记录。
