# 任务进度与恢复

P1 用本地 CLI 记录用户已经做了什么、手里有哪些依据、还有什么需要核对。所有回执和核验结果都由当前用户填写。PikaNix 会检查记录之间是否一致，但无法证明外部作业确实运行过。它不会调用 Nix、启动 Shell、上传数据或签发权限。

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
| `NeedsReview` | 用 `action verify` 记录核对结果。 |
| `Retryable` | 已确认未执行。用 `action retry --after N` 登记下一次尝试，保留原操作编号。 |
| `Failed` | 核对已发生的影响。失败可能伴随部分生效，不能直接重试。 |
| `ReadyForAcceptance` | 可记录下一步，或对照验收条件后用 `task complete TASK --through ACTION --evidence NOTE` 结束。 |
| `Completed`、`Cancelled` | 记录已封存，可查询历史。 |

验收时，`--through` 指定你已核对的最后一个操作编号。如果另一终端先追加了新操作，旧验收请求会被拒绝，请先重新查看任务。

用 `task cancel TASK` 取消未结束的任务。取消会阻止新的进度写入，保留已记录的效果与待核实项。用户仍需单独处理外部作业和恢复工作。

## 升级、备份和回退

默认文件为 `$XDG_STATE_HOME/pikanix/tasks.json`。环境变量未设置或使用相对路径时，使用 `$HOME/.local/state/pikanix/tasks.json`。目录和文件必须属于当前用户，且不能向组或其他用户开放。目录锁协调多个 CLI 进程。请勿同时用文本编辑器修改状态文件，外部程序可能绕过锁。

1. P1 读取 [P0 的 v1 格式](../tests/fixtures/tasks-v1.json) 时保留原文件。首次写入前，先将 v1 原始字节备份到同目录的 `tasks.v1.json.bak` 并核对，再原子替换为 v2。新安装直接使用 v2。程序版本、存储版本和能力版本互相独立。
2. 如果中断后仍是 v1，程序只会复用与原文件逐字节相同的备份。发现备份冲突、主文件缺失但备份仍在、未知版本或无效历史时停止写入。先保存副本并查明原因。若写入命令未返回结果，先查询任务和操作，再决定是否需要补记。不要直接重发 `task create`。
3. P0 无法读取 v2。回退前停止写入，完整保留当前 v2 和旧备份，在独立目录中验证 v1。下面的命令假设 `state_dir` 指向原来的 `pikanix` 状态目录，`p0` 指向旧版可执行文件。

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

旧备份只包含升级前的任务。保留 v2 中的新增记录，优先使用兼容版本向前修复。不要用旧备份覆盖当前数据，也不要通过重做历史操作恢复记录。
