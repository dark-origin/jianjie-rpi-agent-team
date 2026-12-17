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

### 内置配置随仓库分发

仓库内的 `.rpi/agent-team/` 已经带上了一套可直接用的模式、角色与 `config.json`：

```text
.rpi/agent-team/
├─ config.json
├─ modes/   build plan research team test wbs
└─ roles/   coder designer explorer fixer oracle poc reviewer worker writer
```

搜索优先级：**项目内 `.rpi/agent-team/` 高于 `~/.rpi/agent/agent-team/`**。
所以克隆仓库后无需再手工建 配置，开箱即有全套模式与角色。

代价：项目内存在同名文件时，它会**遮蔽**你用户目录里的那份。
想保留全局自定义时，把同名文件从项目 `.rpi/agent-team/` 里删掉即可。

## 模式与角色的区别

两者都承载提示词，但运行位置和能力边界不同，选错会导致功能不可用：

| | 模式（mode） | 角色（role） |
|---|---|---|
| 定义位置 | `agent-team/modes/*.md` | `agent-team/roles/*.md` |
| 运行位置 | 当前会话的主 Agent | 独立子进程 |
| 能否派发子 Agent | ✅ 可以 | ❌ **不能**（`--exclude-tools` 递归守卫） |
| 状态持久化 | 会话分支 | 无 |
| 适合 | 需要多轮、需要调度、需要记忆上下文 | 单次自包含任务 |

**判断依据**：如果这个角色需要调用 `agent_task` / `agent_graph` / `agent_dispatch`，它必须是**模式**，不能是角色。
子进程启动时固定带 `--exclude-tools agent_task,agent_graph,agent_dispatch`，写进角色文件也调不到。

### 内置模式

| 模式 | 用途 |
|---|---|
| `plan` | 把需求转成业务规格，写入 `.spec/` |
| `wbs` | 读规格，先查 `agent_roles`，产出带子代理指派的 WBS 表格；不派发 |
| `team` | 按 `oh-my-opencode-slim` 原版 orchestrator 提示词调度子 Agent，不写代码 |
| `build` | 独立执行单点任务（小改、轻量规划/拆解、调查实践），不派发 |
| `research` | 只读调查与问答，不产出方案 |
| `test` | 全工具全角色，扩展自测专用 |

### 内置角色

| 角色 | 用途 |
|---|---|
| `poc` | 在 `.rpi/poc/<技术点>/` 做最小可运行验证，不碰主代码库 |
| `coder` / `fixer` / `worker` | 实现与机械式修改 |
| `explorer` | 只读调查，返回 `path:line` |
| `oracle` | 架构权衡与根因分析 |
| `reviewer` | 验收闸门，先给 PASS/FAIL |
| `designer` | 前端 UI/UX 设计与评审 |
| `writer` | 文档产出 |

典型链路：

```text
/mode plan            产出 .spec/<时间戳>-<标题>.md
      ↓  切换模式
/mode wbs            读规格 → agent_roles 查角色 → 产出带指派与依赖的 WBS 表格
      ↓  切换模式
/mode team           按 WBS 建图 → agent_graph + agent_dispatch 并行派发
```

`wbs` 是**模式**不是子代理：它不派发任何子 Agent，只负责产出表格。
拆分它出来是为了让「拆解」与「执行」各自上下文干净：拆解不背执行日志，
执行不用重读需求规格。

并行前提：节点之间不能有 `deps`，同一波内互不依赖的节点才会真正同时执行。
并发上限见 `config.json` 的 `concurrency` 段。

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

## 配置

配置分两层：**全局默认值**在 `agent-team/config.json`，**每个模式与角色的专属配置**写在各自 Markdown 文件的 frontmatter 里。

### 全局默认值

`agent-team/config.json`：

```json
{
  "defaults": { "maxTurns": 8, "timeoutSeconds": 300, "injectAs": "append" },
  "modes":   { "default": "build", "allowUnknownSubagents": true },
  "roles":   { "allowUnknown": false, "default": null },
  "concurrency": { "maxParallel": 4, "hardLimit": 32, "groupLimit": 3 },
  "shortcuts": { "nextMode": "tab", "prevMode": "shift+tab" }
}
```

- `injectAs`：`append`（默认，追加到系统提示词之后）或 `replace`（整体替换）。
- `modes.default`：`/mode exit` 后回到的模式名；缺省表示回到原生主 Agent。
- `modes.allowUnknownSubagents`：未进入任何模式时是否允许派发子 Agent。
- `roles.allowUnknown`：是否允许派发未在 `roles/` 中声明的角色名。
- `roles.default`：未指定 `role` 时使用的默认角色名。缺省（`null`）时按搜索根下**首个**可用角色（字母序）解析；一个都没有则报错。**不写死任何角色名。**
- `concurrency.maxParallel`：未显式传 `maxParallel` 时的默认并发数，默认 4。
- `concurrency.hardLimit`：并发硬上限，默认 32，**绝对上限 64**。
- `concurrency.groupLimit`：进度板每组最多展示行数，默认 3，夹到 1–20。
- `shortcuts.nextMode`：切到下一个模式的键位，默认 `tab`。
- `shortcuts.prevMode`：切到上一个模式的键位，默认 `shift+tab`。设为 `null` 或空串可禁用该方向。

### 模式配置

`agent-team/modes/<name>.md` 的 frontmatter：

```yaml
---
label: 规划
description: 只读探索，产出实施方案
tools: [read, bash, docs, mode_submit]
allowedSubagents: [explorer]
submit:
  required: true
  param: plan
injectAs: append
model: { provider: opendesign, model: deepseek-v4.1-flash }   # 可选：进入该模式时切换模型
---

（模式提示词正文）
```

### 角色配置

`agent-team/roles/<name>.md` 的 frontmatter 声明工具白名单、模型与预算；正文即角色提示词：

```yaml
---
description: 实现工程师
tools: [read, bash, edit, write]
maxTurns: 16
timeoutSeconds: 900
model: { provider: opendesign, model: deepseek-v4.1-flash }
---

（角色提示词正文）
```

规则：

- `provider` 与 `model` 必须**同时**给出才生效，只给一半视为未配置（继承调用方）。
- `maxTurns` 夹到 1–32，`timeoutSeconds` 夹到 10–1800。
- 所有字段缺失都不阻塞调用，回退到 `config.json` 的 `defaults`。
- 模式工具列表必须含 `mode_submit`，否则加载时报告「进入后无法退出」。

> 注：仓库里的 `agent-team/roles.json` 是 0.7.x 早期格式，当前代码**不再读取**，
> 以 `config.json` 与 Markdown frontmatter 为准。

## 工具

### `agent_task`

按角色跑一次委派。

```json
{ "role": "reviewer", "task": "评审 src/lib.rs 的错误处理，输出 PASS/FAIL 与 path:line 证据", "maxTurns": 6 }
```

`role` 缺省时按「默认角色解析」规则确定；`maxTurns` / `timeoutSeconds` 可覆盖角色配置。

### `agent_graph`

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

推进一波：本波开始时依赖全部 `done` 的 pending 节点并行启动。新解锁的节点等下一次调用。

并发数由配置决定，三层拦截：

```
请求 maxParallel  →  concurrency.hardLimit（默认 32）  →  ABSOLUTE_MAX（64）
```

被夹小时结果开头会给出说明，不会默默降级。

> 每个子 Agent 是一个完整的 `rpi` 子进程。并发调高是真实的资源开销：
> 16 个并行约相当于同时跑 16 份完整 rpi 进程。`hardLimit` 默认只给 32，
> 调前请确认内存与模型并发配额。

进度板按角色分组展示，每组最多 `concurrency.groupLimit` 行，超出折叠成
「另存 N 个已折叠」；运行中的条目始终优先占位。

### `agent_roles`

列出可用角色及其提示词来源、模型、工具白名单与预算。委派前先用它确认角色名。

## 边界

- 子进程用 `--exclude-tools agent_task,agent_graph,agent_dispatch` 启动，**不能递归编排**。
- 子进程 `--no-session`，不在父会话目录留下会话文件。
- 输出超 40 KB 截断后再回填。
- 取消经 `AtomicBool` 贯通：中止时 kill 子进程，未开始的节点退回 `pending`。
- 子进程不共享父会话上下文，`task` 必须自包含。
- 无 worktree 隔离；并行节点必须写不同文件。

## 局限

- 没有 `council` 多模型投票、图形面板、marketplace —— rpi 扩展 ABI 无对应挂点。
- 与已安装的 `rpi-orchestrator` 是替代关系：两者都占用 `plan`/`dispatch` 语义但工具名不同，可共存；若要避免模型混淆，建议只保留一个。

## 开发

```bash
cargo test                    # 77 个单测
cargo clippy --all-targets    # 静态检查
cargo fmt --check             # 格式检查
cargo build --release         # 产物 target/release/jianjie_rpi_agent_team.dll
```

`unsafe` 只允许出现在 `src/infra/abi.rs` 与 `src/infra/host.rs`（两者均在模块内
单独 `allow`），其余模块受 `unsafe_code = "deny"` 约束。

分层规则、依赖方向与校验命令见 [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)；
TUI 展示面（`/agents`、`/mode`、工具进度）见 [`docs/TUI-INTERFACE.md`](docs/TUI-INTERFACE.md)。
