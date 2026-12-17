# 工具参考

> 版本基准：代码 `src/plugin/dispatch.rs` 的 `TOOL_NAMES`
> **本文件必须与代码同批更新**，详见文末「维护约束」。

本扩展向 rpi 注册 **8 个工具**，分四类：派发（3）、图（1）、模式（3）、诊断（1）。

---

## 1. 工具总览（按分类）

8 个工具分 4 类。**先看这张表定位工具，再看第 2 节的详细参数。**

| 分类 | 工具 | 应用场景 | 关键参数 | 前置条件 | 幂等 |
|---|---|---|---|---|---|
| **派发** | `agent_task` | 单点任务：评审一个文件、定位一个符号、修一个已知错误 | `task`（必填，≤20KB）<br>`role`、`maxTurns`、`timeoutSeconds` | 已进入模式 | ✅ |
| **派发** | `agent_dispatch` | 并行执行一波；按完成顺序收集结果 | `maxParallel`（1–64） | 已进模式 + 有就绪节点 | ❌ 每波改变状态 |
| **派发** | `agent_roles` | 派发前确认角色名；查模型与工具白名单 | 无 | 无 | ✅ |
| **图** | `agent_graph` | 查看 / 建图 / 改图 / 加载 / 清空 | `action`（5 种）<br>`nodes`/`addNodes`/`setDeps`/`reset`<br>`path` | 改图类 action 需无波次运行 | ❌ 按 action |
| **模式** | `mode_switch` | 在 build/plan/research/team/test 间切换 | `action`（list/enter/exit）<br>`mode` | 无 | ✅ |
| **模式** | `mode_current` | 确认当前模式；排查「为什么派发被拒」 | 无 | 无 | ✅ |
| **模式** | `mode_submit` | plan 模式提交方案后退出 | 由模式的 `submit.param` 决定 | 已进入模式 | ❌ 退出后状态变化 |
| **诊断** | `agent_session_probe` | 确认哪种来源能拿到真实会话 UUID | 无 | 无 | ✅ |

### `agent_graph` 的五个 action

合并后单工具承载全部图操作。按「是否改变图」分两类：

| action | 作用 | 改变图 | 波次运行时 |
|---|---|---|---|
| `show` | 输出节点表格 | ❌ | 允许 |
| `set` | 用 `nodes` 参数替换整图 | ✅ | 拒绝 |
| `update` | 局部增删节点、改依赖、重置 | ✅ | 拒绝 |
| `load` | 从文件替换整图 | ✅ | 拒绝 |
| `clear` | 清空图与磁盘快照 | ✅ | 拒绝 |

### 分类速查

```mermaid
graph LR
    subgraph 派发["派发（3）"]
        A1[agent_task]
        A3[agent_dispatch]
        A4[agent_roles]
    end
    subgraph 图["图（1）"]
        B1["agent_graph<br/>show/set/update<br/>load/clear"]
    end
    subgraph 模式["模式（3）"]
        C1[mode_switch]
        C2[mode_current]
        C3[mode_submit]
    end
    subgraph 诊断["诊断（1）"]
        D1[agent_session_probe]
    end
```

### 「幂等」列的含义

| 值 | 含义 | 影响 |
|---|---|---|
| ✅ | 同样参数重复调用结果不变 | 可安全重试 |
| ❌ | 重复调用会改变状态 | 重试前先确认前一次结果 |

**为什么重要**：网络抖动或超时导致工具调用失败时，只有幂等工具能直接重试。

---

## 2. 工具参数详解

### 2.1 `agent_task`

把一个自包含任务派给指定角色的单个子进程，跑完返回结果。

| 参数 | 必填 | 类型 | 边界 | 说明 |
|---|---|---|---|---|
| `task` | ✅ | string | ≤ 20 000 字节 | 任务正文，子 Agent 的全部输入 |
| `role` | | string | 字母/数字/`-`/`_`，≤64 字符 | 缺省见下方「默认角色解析」 |
| `maxTurns` | | integer | 1–32 | 覆盖角色配置 |
| `timeoutSeconds` | | integer | 10–1800 | 覆盖角色配置 |

**场景**：单点任务——评审一个文件、定位一个符号、修一个已知错误。

**约束**：
- 子进程用 `--no-session -p` 启动，看不到父会话，`task` 必须自包含
- 禁用 `agent_task` / `agent_graph` / `agent_dispatch`（递归守卫，子代理不得再编排）
- 输出超 40 KB 截断

**前置**：未进入模式且 `allowUnknownSubagents: false` 时会被白名单拒绝。

### 2.2 默认角色解析

`agent_task` 与 `agent_graph` 的 `role` 参数缺省时，按以下顺序确定：

1. `config.json` 的 `roles.default`（非空时）；
2. 搜索根下**首个**可用角色（按字母序）。

两级都取不到时报错：「没有可用角色：在 roles/ 下放一个角色文件，或在 config.json 里设 roles.default」。

角色由用户在 `roles/` 下自定义，**代码里不写死任何角色名**。`src/domain/naming.rs` 有一个扫描测试守着这条规则：生产代码里一旦出现角色名 / 模式名 / 模型名字面量，测试直接失败。

### 2.3 `agent_graph`

查看、建图、改图、导出、加载、清空。六个 action 操作同一份数据。

| 参数 | 适用 action | 说明 |
|---|---|---|
| `action` | 全部 | `show`（默认）/ `set` / `update` / `load` / `clear` |
| `role` | set / update | 节点未声明 role 时的默认角色，缺省见下方「默认角色解析」 |
| `nodes` | set | 节点数组，**必须非空** |
| `addNodes` | update | 追加节点 |
| `removeIds` | update | 移除节点 |
| `setDeps` | update | 替换依赖，`[{id, deps}]` |
| `reset` | update | 把节点退回 `pending` |
| `path` | load | **输入**路径，必填 |

**节点结构**：

```json
{
  "id": "implement",
  "task": "实现 X",
  "deps": ["design"],
  "role": "coder",
  "maxTurns": 16,
  "timeoutSeconds": 900,
  "expectFile": "src/x.rs",
  "verify": "cargo test x"
}
```

**各 action 的守卫**：

| action | 守卫 |
|---|---|
| `set` | `nodes` 非空；无环；依赖存在；波次运行中拒绝 |
| `update` | 波次运行中拒绝；`setDeps`/`reset` 指向的节点必须存在 |
| `load` | `path` 必填；波次运行中拒绝；`Running` 退回 `Pending` |
| `clear` | 波次运行中拒绝 |
| `show` | 无 |

**代码强制的守卫（全部 action 通用）**：

| 守卫 | 行为 |
|---|---|
| 无环 | 命中时给出环路径，如 `a -> b -> a` |
| 依赖存在 | 引用不存在的节点则拒绝 |
| 完成状态只由 dispatch 写 | 无法手工标记 done |

**持久化**：每次图变动自动写 `~/.rpi/agent/graph.json`（原子写：临时文件 + 改名）。

**导出格式的视觉编码**（不依赖颜色）：

| 状态 | mermaid | dot |
|---|---|---|
| pending | `[label]` | `box` |
| running | `(label)` | `rounded` |
| done | `[[label]]` | `filled, lightgrey` |
| failed | `{{label}}` | `dashed, red` |
| skipped | `>label]` | `dotted` |

**导出示例**：

```
graph TD
    a["a\nworker · pending"]
    b["b\nreviewer · pending"]
    a --> b
```

**为什么合并**：`set` 与 `load` 都在「替换整图」，只是数据来源不同（参数 vs 文件）。分成四个工具时，调用方要先判断「这算编辑还是算管理」，而这个区分本身没有意义。

### 2.4 `mode_switch`

| 参数 | 说明 |
|---|---|
| `action` | `list`（列模式）/ `enter`（进入）/ `exit`（退出），缺省 list |
| `mode` | `action=enter` 时的模式名 |

**场景**：在 build / plan / research / team / test 间切换。

进入模式会同时改写三样东西：系统提示词追加段、活跃工具集、可选模型。状态写进进程级全局槽（不是会话分支）。

### 2.5 `mode_current`

报告当前模式、可用工具清单、可派发角色。

无参数。

**场景**：确认所处模式；排查「为什么派发被拒」。

### 2.6 `mode_submit`

统一退出工具。`submit.required` 的模式必须先提交内容才能退出。

| 参数 | 说明 |
|---|---|
| 由模式的 `submit.param` 决定 | 例如 plan 模式的 `plan` 参数 |

**场景**：plan 模式提交方案后退出。未进入模式时调用会报错。

### 2.7 `agent_session_probe`

对比 `__rpi.sessionId` 与 `GetExecutionContext.sessionId`，判断哪种来源能拿到稳定会话 UUID。

无参数。

**用途**：图按会话 ID 持久化前，先确认 sessionId 是否可靠。`--no-session` 启动的会话两者都返回 `ephemeral`。

> **状态：临时工具。** 持久化方案确定后应移除。

---

## 3. 附带能力（非工具）

### 斜杠命令

| 命令 | 功能 |
|---|---|
| `/mode` | `list`（列模式）、`<name>`（进入）、`<name> <文本>`（进入并自动提交请求）、`exit`、`show` |
| `/agents` | 列出模式与角色（两栏对齐列表）；可加 `modes` / `roles` 过滤 |

### 内置模式

| 模式 | 工具数 | 模型 | 用途 |
|---|---|---|---|
| `build` | 6 | 继承当前 | 独立执行单点任务（小改、轻量规划/拆解、调查实践），不派发 |
| `plan` | 5 | `opendesign/kimi-k2.7-code` | 只读探索，产出业务规格到 `.spec/` |
| `research` | 5 | `magpie/group/fastest-first` | 只读调查与问答 |
| `team` | 7 | `opendesign/kimi-k2.7-code` | 按 `oh-my-opencode-slim` 原版 orchestrator 提示词调度子 Agent |
| `test` | 65 | 继承当前 | 全工具全角色，扩展自测专用 |
| `wbs` | 4 | 继承当前 | 读规格 → `agent_roles` 查角色 → 产出带指派的 WBS 表格；不派发 |

---

## 4. 工具关系图

### 4.1 全景视图

按调用顺序与依赖关系组织。实线表示数据/控制流，虚线表示前置条件。

```mermaid
graph TB
    subgraph prep["① 准备阶段"]
        R["agent_roles<br/>列出角色"]
        MS["mode_switch<br/>进入模式"]
    end

    subgraph single["② 单点派发"]
        T["agent_task<br/>派给一个角色"]
    end

    subgraph batch["③ 批量派发"]
        P["agent_graph<br/>建 DAG"]
        D["agent_dispatch<br/>推进一波"]
    end

    subgraph life["④ 图生命周期"]
        L["agent_graph load<br/>从文件加载"]
        C["agent_graph clear<br/>清空"]
    end

    subgraph diag["⑤ 诊断"]
        MC["mode_current<br/>查当前模式"]
        MSub["mode_submit<br/>提交并退出"]
        SP["agent_session_probe<br/>查 sessionId"]
    end

    R -.确认角色名.-> T
    R -.确认角色名.-> P
    MS -.进入模式.-> T
    MS -.进入模式.-> D
    P -->|nodes| D
    D -->|状态回写| P
    P <-->|自动落盘| E
    L -->|替换| P
    C -->|清空| P
    MC -.确认前置.-> T
    MSub -.退出.-> MS

    style prep fill:#f5f5f5
    style single fill:#e8f4ea
    style batch fill:#e8eef4
    style life fill:#f4efe8
    style diag fill:#f0f0f0
```

### 4.2 派发决策树

不确定该用哪个派发工具时，按此判断。

```mermaid
graph TD
    Start(["有任务要派发"]) --> Q1{"已进入模式？"}
    Q1 -->|否| Fix["先 mode_switch action=enter<br/>或接受白名单拒绝"]
    Q1 -->|是| Q2{"记得角色名？"}
    Q2 -->|否| R2["agent_roles 先查"]
    Q2 -->|是| Q3{"几个任务？"}

    Q3 -->|单个| Q4{"需要并行？"}
    Q4 -->|否| T["agent_task<br/>role + task"]
    Q4 -->|是| P0["其实单个无法并行<br/>用 agent_graph"]

    Q3 -->|多个| Q5{"有依赖关系？"}
    Q5 -->|无| P1["agent_graph set<br/>全部无 deps"]
    Q5 -->|有| P2["agent_graph set<br/>声明 deps"]

    P1 --> Disp["agent_dispatch<br/>一次一波"]
    P2 --> Disp
    P0 --> Disp
    Disp --> Q6{"还有 pending？"}
    Q6 -->|是| Disp
    Q6 -->|否| Done(["结束"])

    style Fix fill:#ffe8e8
    style R2 fill:#fff4e0
    style Disp fill:#e0f0ff
    style Done fill:#e8f4ea
```

### 4.3 任务图状态机

节点在 `agent_dispatch` 驱动下的状态流转。

```mermaid
stateDiagram-v2
    [*] --> pending: agent_graph set
    pending --> running: agent_dispatch 本波启动
    running --> done: 子进程成功 + 验收通过
    running --> failed: 子进程失败 / 验收不通过
    running --> pending: 取消 / 进程中断恢复
    failed --> skipped: 下游节点传染
    pending --> skipped: 上游 failed
    done --> [*]
    skipped --> [*]

    note right of running
        验收包含 expectFile 与 verify
        子进程退出 0 但验收不过 → failed
    end note

    note right of failed
        所有下游自动 skipped
        不会重试，需 agent_graph update reset
    end note
```

---

## 5. 应用场景与交互时序

三个完整场景，从简到繁。每个场景都给出**实际调用序列**与**时序图**。

### 场景 A：单点任务（最小可用）

**需求**：让 explorer 定位一个符号的调用点。

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant M as 主 Agent
    participant R as agent_roles
    participant T as agent_task
    participant S as explorer 子进程

    U->>M: 帮我找 mark_running 在哪调用
    M->>M: 判断：单点任务，用 agent_task
    M->>R: 调用（确认 explorer 存在）
    R-->>M: 8 个角色，含 explorer
    M->>T: role=explorer<br/>task="定位 src/tools/dispatch.rs 里的 mark_running"
    T->>T: 解析角色配置<br/>提示词 + 模型 + 工具白名单
    T->>S: spawn<br/>--append-system-prompt + --tools read,bash
    S->>S: 执行任务（读文件、grep）
    S-->>T: src/tools/dispatch.rs:61
    T-->>M: 结果 + details
    M-->>U: 调用点在 dispatch.rs:61
```

**关键点**：
- `task` 只需一句话，但必须含**锚点**（文件路径 + 符号名）
- 角色提示词已规定输出格式（`path:line`），`task` 不必重复
- 子进程看不到本会话，`task` 必须自包含

---

### 场景 B：多任务并行（典型用法）

**需求**：重构一个模块，需要先调查、再分别改核心与文档、最后评审。

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant M as 主 Agent
    participant P as agent_graph
    participant D as agent_dispatch
    participant G as graph.json
    participant W1 as coder#impl-core
    participant W2 as writer#impl-docs
    participant RV as reviewer

    U->>M: 重构波次调度，权限校验要提前
    M->>P: action=set<br/>investigate → [impl-core, impl-docs] → review
    P->>G: 自动落盘
    P-->>M: 就绪: investigate

    rect rgb(232, 244, 234)
    Note over M,W1: 第一波：单节点
    M->>D: agent_dispatch maxParallel=4
    D->>W1: 派发 investigate (explorer)
    W1-->>D: 定位到 dispatch.rs:43
    D->>G: 状态回写 done
    D-->>M: 本波 1 个完成，就绪: impl-core, impl-docs
    end

    rect rgb(232, 238, 244)
    Note over M,W2: 第二波：两节点并行
    M->>D: agent_dispatch maxParallel=4
    par 并行执行
        D->>W1: impl-core (coder)
        W1-->>D: 重构完成
    and
        D->>W2: impl-docs (writer)
        W2-->>D: 文档更新完成
    end
    D->>G: 状态回写 done x2
    D-->>M: 本波 2 个完成，就绪: review
    end

    rect rgb(244, 239, 232)
    Note over M,RV: 第三波：验收
    M->>D: agent_dispatch
    D->>RV: review (reviewer)<br/>verify="cargo test"
    RV-->>D: PASS
    D->>G: 状态回写 done
    D-->>M: 全部完成
    end

    M->>P: action=show（查看最终状态）
    M-->>U: 三波完成，全部 done
```

**关键点**：
- **一次 dispatch 只推进一波**，所以要调三次
- 第二波的 `impl-core` 与 `impl-docs` **无 deps 关系**，才真正并行
- 每个节点完成后自动落盘，进程中断可恢复
- `verify="cargo test"` 是硬验收，子进程输出 PASS 但测试失败仍记 `failed`

---

### 场景 C：失败与恢复

**需求**：演示节点失败、下游跳过、人工修复后重跑。

```mermaid
sequenceDiagram
    autonumber
    participant M as 主 Agent
    participant D as agent_dispatch
    participant U as 用户
    participant W as coder#fix-lint
    participant G as graph.json

    Note over M,G: 假设图：fix-lint → verify → deploy

    M->>D: agent_dispatch
    D->>W: 派发 fix-lint<br/>verify="cargo clippy -D warnings"
    W->>W: 改了代码，但 clippy 仍有 3 个 warning
    W-->>D: 子进程退出 0
    D->>D: 执行 verify → 退出码非 0
    D->>G: 标记 failed
    D->>G: 下游 verify、deploy 标记 skipped
    D-->>M: fix-lint failed，下游已跳过

    M->>U: 节点失败，clippy 报 3 个 warning<br/>需要人工判断是否放宽
    U->>M: 修掉 warning，重跑

    rect rgb(255, 240, 224)
    Note over M,D: 重跑失败节点
    M->>M: agent_graph action=update reset=["fix-lint"]
    M->>D: agent_dispatch
    D->>W: 重新派发 fix-lint
    W-->>D: 通过
    D->>G: done
    D-->>M: 就绪: verify
    end

    M->>D: agent_dispatch（继续）
    Note over M,D: verify 与 deploy 依次执行
```

**关键点**：
- **`verify` 失败不看子进程退出码**——这是硬验收的意义
- 失败会让**所有下游传递式跳过**，不会带着坏状态继续
- 恢复必须显式 `agent_graph action=update reset=["id"]`，不会自动重试
- 也可以 `agent_graph action=load` 从磁盘快照恢复，但 `Running` 会退回 `pending`

---

### 场景 D：跨会话恢复

**需求**：调度到一半，rpi 进程重启，从磁盘继续。

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant P1 as rpi 进程 A
    participant G as graph.json
    participant P2 as rpi 进程 B

    U->>P1: 建立 5 节点图
    P1->>G: 自动落盘
    P1->>P1: dispatch 第一波
    P1->>G: n1 done
    P1->>P1: dispatch 第二波
    P1->>G: n2 running（已标记）
    Note over P1: 进程崩溃 / 用户关闭

    U->>P2: 重新打开 rpi
    P2->>G: restore_graph_from_disk()
    G-->>P2: 读到 5 节点
    P2->>P2: n2 的 running 退回 pending<br/>note="上次进程中断，已退回待调度"
    P2->>P2: n1 保持 done
    U->>P2: agent_graph action=show
    P2-->>U: n1 done, n2 pending（已恢复）, 其余 pending
    U->>P2: agent_dispatch（继续）
```

**关键点**：
- 恢复在**插件注册期**自动执行，不需要用户操作
- `Running` 必然退回 `Pending`——子进程早死了，保留会让图永久卡死
- `Done` / `Failed` / `Skipped` 原样保留
- 恢复只发生在内存图为空时，不会覆盖运行中的图

---

### 场景 E：跨会话隔离与迁移

**需求**：两个会话并行跑不同任务图，互不干扰；也要能把图迁到另一台机器。

```mermaid
sequenceDiagram
    autonumber
    participant A as 会话 A（uuid-a）
    participant B as 会话 B（uuid-b）
    participant FA as graphs/uuid-a.json
    participant FB as graphs/uuid-b.json

    A->>FA: agent_graph set → 自动落盘
    B->>FB: agent_graph set → 自动落盘
    Note over FA,FB: 两份文件互相独立，无竞争

    A->>A: agent_graph show → 读 uuid-a.json
    B->>B: agent_graph show → 读 uuid-b.json

    Note over A,FB: 会话 A 看不到 B 的图

    A->>A: agent_graph load path=docs/plan-graph.json
    A->>FA: 替换后落盘到自己的 uuid-a.json
    Note over FB: B 的文件不受影响
```

**关键点**：
- 文件路径：`<项目>/.rpi/agent-team/graphs/<sessionId>.json`
- 每个 session 只读写自己的文件，并行安全
- `load` 是**替换**语义，不是合并——节点 id 冲突时合并规则会非常复杂
- 波次运行中禁止 `load` / `clear`

---

## 6. 持久化数据

| 文件 | 内容 |
|---|---|
| `<项目>/.rpi/agent-team/graphs/<sessionId>.json` | 任务图，每次改动自动落盘；按会话隔离 |
| `~/.rpi/agent/agent-team/roles/*.md` | 角色定义 |
| `~/.rpi/agent/agent-team/modes/*.md` | 模式定义 |
| `~/.rpi/agent/agent-team/config.json` | 全局默认值 + 并发配置 |
| `~/.rpi/agent/logs/jianjie-rpi-agent-team.jsonl` | 结构化日志 |

---

## 7. 与宿主原生工具的重叠

宿主另有 4 个语义相近的工具：

| 本扩展 | 宿主原生 | 差异 |
|---|---|---|
| `agent_task` | `subagent` | 功能等价，都是独立子进程 |
| `agent_graph` + `agent_dispatch` | `plan` + `dispatch` | 功能等价，都是内存 DAG |
| — | `delegate_task` | 宿主独有：**共享**当前工作区/工具/模型的子会话 |

**本扩展的独特价值**：角色的提示词、模型、工具白名单通过 `--append-system-prompt` 和 `--tools` 固化到子进程，同一角色跨调用行为一致。宿主原生工具只记录 role 名字，不加载角色配置。

建议二选一使用，避免模型在两套同类工具间摇摆。

---

## 维护约束

**改代码时必须同批更新本文件。** 具体检查点：

| 代码变更 | 必须同步 |
|---|---|
| 增删 `TOOL_NAMES` 中的条目 | 更新本文件的工具清单与数量 |
| 改动工具参数或边界 | 更新对应工具的参数表 |
| 改动工具行为或守卫 | 更新行为说明 |
| 改动 `schema.rs` 的描述 | 核对本文件是否仍准确 |
| 删除临时工具（如 `agent_session_probe`） | 从本文件删除对应小节 |

**校验方式**：文档中的工具名应与代码一致。

```bash
# 列出代码中的工具名（应为 8）
grep -A 10 'pub const TOOL_NAMES' src/plugin/dispatch.rs | grep -cE '^\s+"[a-z_]+",'

# 列出文档总览表中的工具（应为 8）
sed -n '/^## 1. 工具总览/,/^### 分类速查/p' docs/TOOLS.md | grep -cE '^| **'
```

两边数量应相等，当前为 **8**（含临时诊断工具 `agent_session_probe`）。

`agent_graph` 一个工具承载五个 action，因此第 2 节只有 6 个小节（`agent_graph` 覆盖了原 set/update/show/load/clear 五个工具）。
