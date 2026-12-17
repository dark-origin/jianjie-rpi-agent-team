# jianjie-rpi-agent-team 项目约定

给 rpi 提供按角色固化提示词的能力，以及基于角色的任务图（DAG）调度。

---

## 文档同步（硬性约束）

**代码变更必须同批更新对应文档**，不得分批提交。

| 代码位置 | 必须同步的文档 | 触发条件 |
|---|---|---|
| `src/plugin/dispatch.rs` 的 `TOOL_NAMES` | `docs/TOOLS.md` | 增删工具 |
| `src/tools/<tool>/schema.rs` | `docs/TOOLS.md` | 改参数名/类型/边界/描述 |
| `src/tools/<tool>/run.rs` 的行为与守卫 | `docs/TOOLS.md` | 改执行逻辑、新增保护 |
| 分层结构、模块职责 | `docs/ARCHITECTURE.md` | 移动模块、新增层 |
| `/agents`、`/mode`、进度板、快捷键 | `docs/TUI-INTERFACE.md` | 改输出格式或键位行为 |
| 新增/删除模式 | `docs/TOOLS.md` 第 5 节 | 改 `agent-team/modes/*.md` |
| 版本号或安装方式 | `README.md` | 改 `Cargo.toml` 版本 |

### 提交前检查

```bash
# 1. 代码中的工具名
grep -A 15 'pub const TOOL_NAMES' src/plugin/dispatch.rs

# 2. 文档中的工具名
grep -oE '^### `[a-z_]+`' docs/TOOLS.md

# 3. 两边条目数应相等
```

工具数量当前为 **8**（含临时诊断工具 `agent_session_probe`）。

**发现文档与代码不一致时，优先修代码或文档中的事实错误，不要留着「以后再说」。**

---

## 分层约束

依赖方向严格单向，下层不得引用上层：

```
plugin   ← ABI 边界与注册装配
  ↑
tools    ← 工具实现
  ↑
runtime  ← 句柄、状态机、进度板
  ↑
catalog  ← 展示面渲染
  ↑
domain   ← 业务规则
  ↑
infra    ← 路径、日志、ABI 胶水（零业务依赖）
```

### 命名约束

**模式、角色、模型都是用户可配置的**，代码里不得写死它们的名称：

| 类别 | 来源 | 禁止出现在生产代码 |
|---|---|---|
| 模式名 | `modes/*.md` 的文件名 | ✅ 禁止 |
| 角色名 | `roles/*.md` 的文件名 | ✅ 禁止 |
| 模型名 / provider 名 | 各 frontmatter | ✅ 禁止 |

`src/domain/naming.rs` 提供两个东西：

- `host_tool::*` —— **宿主工具名**（`agent_task` 等）。这些是扩展与宿主之间的 ABI，不随用户配置改变，可以写死，但只允许在该模块集中定义。
- 三个扫描测试 —— 遍历 `src/`，一旦生产代码出现上述名字字面量就失败。

写新代码时若需要「默认角色」「默认模式」这类概念，从 `config.json` 读，不要写死具体名字。

### 配置搜索优先级

**项目内 `.rpi/agent-team/` 高于 `~/.rpi/agent/agent-team/`**，同名文件项目优先。

三条加载路径必须一致（历史上曾不一致，导致同名文件谁生效取决于走哪条代码路径）：

| 路径 | 实现 | 语义 |
|---|---|---|
| `config.json` | `Config::load` | 首个命中即返回 |
| 模式 / 角色合并 | `Loaded::load` | **反向遍历**后 `insert`，项目覆盖全局 |
| 单角色提示词 | `roles::read_first` | 首个命中即停止 |

改 `search_roots` 的顺序时要同步检查这三处。回归测试：`project_modes_take_precedence_over_home`。

### 工具目录约定

每个工具一个目录，内含 `run.rs`（实现）与 `schema.rs`（参数定义）。
被 2 个以上工具使用的代码放 `src/tools/utils/`，单工具专用逻辑留在自己的模块里。

```text
src/tools/
├─ mod.rs        注册清单 + 分发（薄，不含实现）
├─ utils/        共享：params / result / role / stream
├─ task/         agent_task
├─ graph/        agent_graph（mod / edit / io / schema）
├─ dispatch/     agent_dispatch
├─ roles/        agent_roles
└─ session_probe/ agent_session_probe（临时诊断）
```

**不要在 `tools/mod.rs` 里写实现**——它只做「按名字取 schema」与「按名字分发」。

校验命令（输出应为空）：

```bash
grep -rn "crate::domain\|crate::runtime\|crate::tools\|crate::catalog\|crate::plugin" src/infra/
grep -rn "crate::runtime\|crate::tools\|crate::catalog\|crate::plugin" src/domain/
grep -rn "crate::runtime\|crate::tools\|crate::plugin" src/catalog/
```

---

## 并发与状态

| 状态 | 作用域 | 位置 |
|---|---|---|
| 模式运行态 | **进程级**（不分会话） | `domain/mode/state.rs` 的 `STATE` |
| 任务图 | **进程级**（不分会话） | `runtime/mod.rs` 的 `GRAPH` |
| 工具句柄 | 进程级，`destroy` 时清理 | `runtime/mod.rs` 的 `HANDLES` |
| 宿主通道 | 进程级 | `plugin/dispatch.rs` 的 `HOST` |

**为什么不分会话**：一个 rpi 进程同一时刻只可能处于一个模式、只有一张在跑的图。按 sessionId 分会话存储曾连续导致三处状态错位（`restore` 写死 key、`ephemeral` 与真实 UUID 不匹配、新桶拿不到恢复状态），最终改为进程级单例才消除。

**改动这些状态前先读 `domain/mode/state.rs` 顶部关于 `STATE` 的说明。**

---

## 工具结果格式

工具返回值必须是**单个完整 JSON**：

```json
{ "content": [{ "text": "..." }], "details": { "markdown": true } }
```

硬约束：

- **绝不能在 JSON 字符串尾部追加任何非 JSON 内容**。历史上有过 `inline_block` 把清单拼在结果后面，导致宿主解析失败、表现为「工具成功但内容为空」。
- `details.markdown = true` 由 `infra::payload::payload()` 统一注入，不要在各工具里手写
- 正文用两栏对齐列表而非 Markdown 表格——rpi 1.2.1 的 TUI 不渲染工具结果里的表格语法

---

## 子 Agent 提示词

拼接顺序（`domain/subagent_prompt.rs`）：

```
角色正文（roles/<name>.md）
  → SUBAGENT_CONTEXT（无条件：身份、不可交互、信息不足先自查）
  → 条件追加（按 frontmatter 的 tags 命中，如 vision）
```

**不要在角色文件里重复写边界指令**——那会导致同一约束说两遍，措辞还容易漂移。

---

## 验证纪律

改完代码后按顺序跑，全部通过才算完成：

```bash
cargo fmt --check
cargo clippy --offline --all-targets    # 必须 0 error 0 warning
cargo test --offline                    # 必须全绿
cargo build --release --offline
```

安装后清理旧 DLL，只留最新一个：

```bash
rpi install --path . --force
ls -t ~/.rpi/agent/extensions/jianjie_rpi_agent_team*.dll | tail -n +2 | xargs -r rm -f
```

**多个 DLL 并存会导致宿主加载错误的版本**，表现为「改了代码但行为没变」。

---

## 测试注意事项

`STATE`、`GRAPH`、`HANDLES` 都是进程级静态，测试并行跑会互相污染。

| 场景 | 做法 |
|---|---|
| 测试涉及模式状态 | 开头调 `state::reset_state()` |
| 测试涉及任务图 | 用独立节点 id，或开头 `with_graph` 重置 |
| 断言涉及共享状态 | 只断言自己写入的部分，不要断言「全世界」 |

---

## 文档清单

| 文件 | 内容 |
|---|---|
| `README.md` | 安装、角色配置、工具概要 |
| `docs/TOOLS.md` | 8 个工具的完整参数与场景 |
| `docs/ARCHITECTURE.md` | 分层结构、依赖方向、数据流 |
| `docs/TUI-INTERFACE.md` | `/agents`、`/mode`、进度板的输出格式 |
