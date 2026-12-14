# jianjie-rpi-agent-team

给 rpi 补上「按角色固化提示词」的能力，并提供基于角色的任务图（DAG）调度。

## 为什么需要它

rpi 现有的两类委派都不支持按角色固化提示词：

| 方案 | 角色提示词 | 工具隔离 | DAG 调度 |
|---|---|---|---|
| `rpi-subagents`（`delegate_task`） | ❌ 继承父会话 | ❌ | ❌ |
| `rpi-orchestrator`（`subagent`/`plan`/`dispatch`） | ❌ `role` 仅记录 | ❌ | ✅ |
| **本扩展** | ✅ 提示词文件 | ✅ `--tools` | ✅ |

关键差异在子进程启动参数：本扩展会额外传

```text
--append-system-prompt <角色提示词内容>
--tools <角色工具白名单>
```

因此同一个模型在不同角色下行为一致、可复现，而不是每次在 `task` 里重写人设。

## 安装

```bash
rpi install --path D:\Project\rpi-extension\jianjie-rpi-agent-team
```

或本地开发：

```bash
cd D:\Project\rpi-extension\jianjie-rpi-agent-team
rpi dev
```

## 角色定义

角色 = `agent-team` 目录下的一个 Markdown 文件，文件名即角色名。

搜索顺序（后者覆盖前者）：

```text
<项目>/.rpi/agent-team/<preset>/<role>.md
<项目>/.rpi/agent-team/<role>.md
$RPI_CODING_AGENT_DIR/agent-team/<preset>/<role>.md
~/.rpi/agent/agent-team/<role>.md
```

支持两种后缀：

| 文件 | 效果 |
|---|---|
| `<role>.md` | 角色提示词主体 |
| `<role>_append.md` | 追加在主体之后 |

与 `oh-my-opencode-slim` 的提示词目录约定一致，可直接复用既有角色文件。

角色名只允许字母、数字、`-`、`_`，防止路径穿越。

## 角色配置

`agent-team/roles.json`，与提示词文件同级：

```json
{
  "defaults": { "maxTurns": 8, "timeoutSeconds": 300 },
  "roles": {
    "coder": {
      "provider": "opendesign",
      "model": "deepseek-v4.1-flash",
      "tools": "read,edit,write,bash",
      "maxTurns": 16,
      "timeoutSeconds": 900
    },
    "reviewer": {
      "tools": "read,bash"
    }
  }
}
```

规则：

- `provider` 与 `model` 必须**同时**给出才生效，只给一半视为未配置（继承调用方）。
- `maxTurns` 夹到 1–32，`timeoutSeconds` 夹到 10–1800。
- 所有字段缺失都不阻塞调用，回退到 `defaults`。

## 工具

### `agent_task`

按角色跑一次委派。

```json
{ "role": "reviewer", "task": "评审 src/lib.rs 的错误处理，输出 PASS/FAIL 与 path:line 证据", "maxTurns": 6 }
```

`role` 缺省为 `worker`；`maxTurns` / `timeoutSeconds` 可覆盖角色配置。

### `agent_plan`

编辑会话级任务图。

| action | 参数 |
|---|---|
| `set` | `nodes`（非空数组，替换整图） |
| `update` | `addNodes` / `removeIds` / `setDeps` / `reset` |
| `show` | 无 |

节点：

```json
{
  "id": "review",
  "task": "评审实现",
  "deps": ["implement"],
  "role": "reviewer",
  "maxTurns": 8,
  "timeoutSeconds": 600,
  "expectFile": "dist/report.md",
  "verify": "cargo test -q"
}
```

代码强制的守卫：

- 提交前校验 id 唯一、依赖存在、**无环**（命中时给出环路径）；
- `expectFile` 路径必须存在，`verify` 命令必须退出 0，否则节点记 `failed`；
- 失败的节点让下游**传递式** `skipped`；
- 就绪集合为空但仍有 pending 时报「无进展」，不死循环；
- 调度运行期间 `set` / `update` 返回 busy 错误；
- 完成状态只由 `dispatch` 写入，无法手工标记 done。

### `agent_dispatch`

推进一波：本波开始时依赖全部 `done` 的 pending 节点并行启动，上限 `maxParallel`（默认 4，夹到 1–16）。新解锁的节点等下一次调用。

### `agent_roles`

列出可用角色及其提示词来源、模型、工具白名单与预算。委派前先用它确认角色名。

## 边界

- 子进程用 `--exclude-tools agent_task,agent_plan,agent_dispatch` 启动，**不能递归编排**。
- 子进程 `--no-session`，不在父会话目录留下会话文件。
- 输出超 40 KB 截断后再回填。
- 取消经 `AtomicBool` 贯通：中止时 kill 子进程，未开始的节点退回 `pending`。
- 子进程不共享父会话上下文，`task` 必须自包含。
- 无 worktree 隔离；并行节点必须写不同文件。

## 局限

- 没有 `council` 多模型投票、TUI 面板、marketplace —— rpi 扩展 ABI 无对应挂点。
- 与已安装的 `rpi-orchestrator` 是替代关系：两者都占用 `plan`/`dispatch` 语义但工具名不同，可共存；若要避免模型混淆，建议只保留一个。

## 开发

```bash
cargo test            # 24 个单测
cargo clippy --all-targets
cargo build --release # 产物 target/release/jianjie_rpi_agent_team.dll
```

ABI 胶水集中在 `src/abi.rs`（唯一允许 `unsafe` 的模块），其余模块 `unsafe_code = "deny"`。
