# 架构与分层

> 版本基准：0.7.12 ｜ 代码基准：`src/` ｜ 随代码同批更新

## 1. 分层

依赖方向自上而下**单向**，任何一层都不得反向引用上层。

```text
src/
├─ lib.rs        入口：只做模块声明与 export_plugin!（21 行）
├─ plugin/       ABI 边界与注册装配
│   ├─ dispatch.rs   宿主通道、工具分发、poll/cancel/destroy
│   ├─ commands/     /mode、/agents 与模式工具转接
│   ├─ hooks.rs      提示词注入、会话状态恢复
│   └─ registry.rs   注册挂点（只表达「注册了什么」）
├─ tools/        7 个工具的实现
│   ├─ mod.rs        agent_task / agent_plan / agent_dispatch / agent_roles
│   └─ schema.rs     工具 schema 与描述
├─ runtime/      句柄、状态机、进度板
│   ├─ mod.rs        Slot / HANDLES / SessionGraph
│   └─ progress.rs   Board 进度渲染
├─ catalog/      展示面渲染（模式 + 角色清单）
├─ domain/       业务规则
│   ├─ mode/         config（定义加载）/ state（运行态）/ tools / constants
│   ├─ roles.rs      提示词文件解析与搜索
│   ├─ config.rs     通用配置
│   ├─ graph.rs      任务图 DAG
│   ├─ verify.rs     expectFile / verify 验收
│   ├─ spawn.rs      子进程启动
│   └─ proctree.rs   进程树终止
└─ infra/        零业务依赖
    ├─ paths.rs      路径解析（agent home、搜索根）
    ├─ diag.rs       JSONL 日志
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
