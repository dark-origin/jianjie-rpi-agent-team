# 架构与分层

> 版本基准：0.7.12 ｜ 代码基准：`src/` ｜ 随代码同批更新

## 1. 分层

依赖方向自上而下**单向**，任何一层都不得反向引用上层。

```text
src/
├─ lib.rs        入口：只做模块声明与 export_plugin!
├─ plugin/       ABI 边界与注册装配
│   ├─ dispatch.rs   宿主通道、工具分发、poll/cancel/destroy
│   ├─ commands/     /mode、/agents 与模式工具转接
│   ├─ hooks.rs      提示词注入、会话状态恢复
│   └─ registry.rs   注册挂点（只表达「注册了什么」）
├─ tools/        8 个工具：每个一目录，schema 就近
│   ├─ mod.rs        注册清单 + 分发（薄）
│   ├─ utils/        共享代码（被 2+ 工具使用）
│   │   ├─ params.rs   参数读取（纯函数）
│   │   ├─ result.rs   结果 JSON 构造
│   │   ├─ role.rs     角色解析 + 白名单校验
│   │   └─ stream.rs   子进程输出摘要
│   ├─ task/         agent_task     （run.rs + schema.rs）
│   ├─ graph/        agent_graph    （mod / edit / io / schema）
│   ├─ dispatch/     agent_dispatch （run.rs + schema.rs）
│   ├─ roles/        agent_roles    （run.rs + schema.rs）
│   └─ session_probe/ agent_session_probe（临时诊断）
├─ runtime/      句柄、状态机、进度板、任务图
│   ├─ mod.rs        Slot / HANDLES / GRAPH / with_graph
│   └─ progress.rs   Board 进度渲染
├─ catalog/      展示面渲染（模式 + 角色清单）
├─ domain/       业务规则
│   ├─ mode/         config / state / tools / constants
│   ├─ roles.rs      提示词文件解析与搜索
│   ├─ config.rs     通用配置
│   ├─ graph.rs      任务图 DAG
│   ├─ graph_store.rs 图持久化（按 sessionId 落盘）
│   ├─ subagent_prompt.rs 子 Agent 提示词追加层
│   ├─ verify.rs     expectFile / verify 验收
│   ├─ spawn.rs      子进程启动
│   └─ proctree.rs   进程树终止
└─ infra/        零业务依赖
    ├─ paths.rs      路径解析（agent home、搜索根）
    ├─ diag.rs       JSONL 日志
    ├─ payload.rs    工具结果 JSON 构造
    ├─ abi.rs        ABI 参数解析（唯一 allow(unsafe)）
    ├─ host.rs       宿主 runtime_action 封装
    └─ frontmatter.rs YAML frontmatter 解析
```

## 2. 依赖规则

| 层 | 允许依赖 | 禁止依赖 |
|---|---|---|
| `infra` | SDK、标准库 | `domain` / `runtime` / `tools` / `catalog` / `plugin` |
| `domain` | `infra` | `runtime` / `tools` / `catalog` / `plugin` |
| `catalog` | `domain`、`infra` | `runtime` / `tools` / `plugin` |
| `runtime` | `domain`、`infra` | `tools` / `plugin` |
| `tools` | `domain`、`infra`、`runtime` | `plugin` |
| `plugin` | 全部 | — |

校验命令：

```bash
# infra 不得引用任何上层，输出应为空
grep -rn "crate::domain\|crate::runtime\|crate::tools\|crate::catalog\|crate::plugin" src/infra/

# domain 不得引用 runtime / tools / catalog / plugin，输出应为空
grep -rn "crate::runtime\|crate::tools\|crate::catalog\|crate::plugin" src/domain/
```

## 3. 已消除的历史问题

| 问题 | 原因 | 处理 |
|---|---|---|
| `mode::config` ⇄ `mode::state` 循环 | 共用的 `SUBMIT_TOOL` 放在 `state`，而 `config` 校验需要它 | 常量下沉到 `domain::mode::constants`，两侧只依赖它 |
| `config → roles` 分层倒置 | `Config::load` 直接调 `roles::search_roots` | 路径解析下沉到 `infra::paths` |
| `diag → roles` 日志依赖业务 | 日志路径需要 `agent_home` | 改用 `infra::paths::agent_home` |
| `catalog → mode::state` 反向依赖 | 展示层自行读取当前模式 | 改为 `inline_block(params, active)` 由调用方注入 |
| `domain::mode::tools → runtime::Slot` | 签名占位，函数体内未使用 | 删除该参数 |
| `lib.rs` 混装五类职责 | 单文件累积 | 拆为 `plugin/{dispatch,commands,hooks,registry}` |

## 4. 数据流

```text
工具调用
  └─ plugin::dispatch::start()        解析参数、登记句柄、起后台线程
       └─ dispatch(name, params, slot)
            ├─ tools::run_*           派发面（task/plan/dispatch/roles）
            └─ commands::run_mode_*   模式面（switch/current/submit）
                 └─ domain::mode::tools::run_*
                      └─ domain::mode::state   进入/退出/持久化

宿主轮询
  └─ plugin::dispatch::poll()         非阻塞读 Slot，回吐进度
       └─ runtime::progress::Board::take_if_changed()
```

## 5. ABI 边界

`infra::abi` 与 `infra::host` 是全仓库仅有的 `unsafe` 落点：

- `Cargo.toml` 全局 `unsafe_code = "deny"`，这两处按模块 `allow`；
- `StbString` 由宿主分配 → 插件读取 → 插件用宿主 `free_string` 归还；
- 非法 JSON 返回 `Value::Null`，绝不在 ABI 边界 panic。

新增 ABI 调用一律加进这两处，不要把 `unsafe` 撒到业务模块。

## 6. 日志

单入口 `infra::diag::log(event, fields)`，写出：

```
~/.rpi/agent/logs/jianjie-rpi-agent-team.jsonl
```

关键事件：`plugin.register`、`tool.begin`、`tool.done`、`catalog.build`、`catalog.inline`、`command.agents`、`session.restore`。

关于 stderr：**常规事件只写文件，不写 stderr**。TUI 宿主会把扩展的 stderr
渲染在界面输入框附近，早先每条日志都镜像一份，导致 `plugin.register` 这类
启动必发事件每次都会在界面上冒出整行 JSON。

只有两类内容会写 stderr：

| 来源 | 场景 |
|---|---|
| `infra::diag::log_error` | 业务层真出错（带 `level: error`） |
| `infra::diag` 内部 | 序列化失败、日志目录创建失败、写入失败 |
