# TUI 展示面

> 版本基准：0.7.12 ｜ TUI 是当前**唯一**的展示面

## 1. 现状

本扩展没有图形面板。桌面 Inspector 面板已在 0.7.12 下线，原因与证据见第 5 节。
所有面向人的输出都走 TUI 的两条通道：

| 通道 | 入口 | 渲染形态 |
|---|---|---|
| 斜杠命令 | `/mode`、`/agents` | TUI 消息区，Markdown |
| 工具进度 | `partial` 回调 | tool-message-progress 实时行 |
| 状态栏 | `SetStatus`（action 18） | 内置 footer 追加段 |

状态栏文本格式：

```text
模式: 规划 · kimi-k2.7-code     # 该模式配了 model
模式: 执行                       # 未配 model，继承当前
```

> **为什么状态栏要带模型名**：rpi 1.2.1 把插件触发的 `SetModel` 当作
> 临时切换（changelog: "keep temporary model switches out of settings.json"），
> TUI 顶部的模型指示器不会刷新。状态栏是扩展唯一能控制的显示面，
> 因此在切换时显式带上目标模型名，让结果可见。

### 模型切换的持久化边界

| 维度 | 行为 |
|---|---|
| **本次会话** | 进入模式即切到配置的模型，子 Agent 继承 |
| **退出模式** | 还原进入前的模型（前态的 `model`/`provider` 随状态持久化） |
| **重启会话** | `restore()` 重放模式，同时重新应用其模型绑定 |
| **顶部模型指示器** | **不刷新**——宿主只在自身切换时 emit `model_select`，插件无法驱动 |

模型绑定随模式状态一起落盘到会话分支的 custom entry，因此**跨重启的持久化
已实现**；不持久化的只是「宿主顶部指示器的显示」，两者是不同层面的事。

## 2. `/agents`

```text
/agents          全部（模式段 + 角色段）
/agents modes    仅模式
/agents roles    仅角色
```

输出为两栏对齐列表，两段同源（`catalog::build`）：

```text
模式（主 Agent）3 个
  build         执行  正常实现模式，可写文件  工具 9 个  可派发 全部  用户级
  plan          规划  只读探索，产出实施方案  工具 4 个  可派发 explorer  用户级  ←当前

角色（子 Agent）9 个
  coder         实现工程师  模型 继承  工具 4 个  轮数 16  超时 900s  用户级
  explorer      只读调查    模型 fastest-first  工具 2 个  轮数 8  超时 600s  用户级
```

### 为什么不用 Markdown 表格

rpi 1.2.1 的 TUI **不渲染**工具结果里的 Markdown 表格语法，`| a | b |` 与
`###` 会原样打印。实测结论：

| 查证项 | 结果 |
|---|---|
| 宿主的 `details.markdown` 开关 | 二进制里只存在于发布说明文本，无实现代码 |
| rpi 版本 | 1.2.1，`updates refresh` 确认已是最新 |
| 同项目 `jianjie-rpi-state` 的实践 | `PANEL_OK` 恒为 `false`，面板通道在实机被放弃 |

因此改用**两栏对齐列表**：左栏名称按显示宽度补齐，右栏细节用双空格分隔。
无论宿主管不管 Markdown，纯文本都能读。

宽度计算在 `catalog::display_width`：CJK 与全角符号按 2 列计，其余按 1 列。

标记位：

| 标记 | 含义 |
|---|---|
| 当前 | 本会话已进入该模式 |
| 默认 | `config.json` 的 `modes.default` |
| **提示词缺失** | 角色配置文件存在但正文为空 |
| 未知 | 无法判定来源层级，不做猜测 |

## 3. `/mode`

```text
/mode                 列出全部模式
/mode <name>          进入模式
/mode <name> <文本>   进入模式并自动提交请求
/mode exit            退出模式，还原工具集
/mode show            报告当前模式
```

进入模式会同时改写三样东西：系统提示词追加段、活跃工具集、可选模型。
状态写进进程级全局槽（不是会话分支），重启后靠插件注册期恢复。

## 3.1 快捷键切换模式

在输入框按 **Tab** 切到下一个模式，**Shift+Tab** 切到上一个。

```
当前 build → 按 Tab → orchestrator → 按 Tab → plan → ... → test → 按 Tab → build
```

### 切换顺序

以 `config.json` 的 `modes.default` 为首，其余按字母序：

```text
default = build  →  build → orchestrator → plan → research → test → build
```

`default` 指向不存在的模式时忽略它，只用字母序。

### 未进入模式时

| 按键 | 目标 |
|---|---|
| Tab | 序列首项（即 `modes.default`） |
| Shift+Tab | 序列末项 |

两个方向都能一步进入有效模式。

### 自定义键位

```json
{ "shortcuts": { "nextMode": "ctrl+tab", "prevMode": "f4" } }
```

| 字段 | 默认 | 说明 |
|---|---|---|
| `nextMode` | `tab` | 切到下一个模式 |
| `prevMode` | `shift+tab` | 切到上一个模式 |

设为 `null` 或空串即禁用该方向。

### 边界行为

| 情况 | 行为 |
|---|---|
| 只有一个模式 | 按键被消费但什么也不做，日志记 `skip / too-few-modes` |
| 长按 | 只响应 `press`，忽略 `release` / `repeat`，不会连跳 |
| 切换失败（配置损坏） | 保留原模式，日志记 `shortcut.mode` 错误 |
| 输入框有文本 | 不影响文本内容 |
| 模式配了 `model` | 切换时**同时换模型**（实测有效） |
| 模式未配 `model` | 模型保持不变，不报错 |

### 实现说明

`register_shortcut` 只声明「这个键归我」，实际派发走 `EventTag::Input` 事件——
回调收到按键 JSON，扩展自己判断键位。与 `jianjie-rpi-state` 的 F2 是同一套机制。

> **已知风险**：Tab 在 TUI 里通常用于补全。若宿主先消费该键，扩展收不到事件，
> 表现为「按 Tab 没反应」。此时改用 `ctrl+tab` 或其他空闲键即可，
> 不需要改代码——只改配置。

## 4. 工具进度

派发类工具在运行期通过 `poll` 的 `partial` 回调推送状态板文本。状态板**按角色分组**，
每组最多 `concurrency.groupLimit` 行（默认 3），超出折叠：

```text
agent_dispatch (24 个节点) · 12s · 运行 3 / 完成 19 / 失败 2 / 排队 0

[coder] 12 个 · 运行 2 / 完成 9 / 失败 1
▶ coder#impl-api — running
▶ coder#impl-ui — running
✔ coder#impl-db — done · 迁移已就绪
  … 另存 9 个已折叠

[reviewer] 12 个 · 运行 1 / 完成 10 / 失败 1
▶ reviewer#audit — running
✔ reviewer#lint — done · PASS
✘ reviewer#typecheck — failed · 3 处类型错误
  … 另存 9 个已折叠
```

为什么折叠：并发上限可配到几十个节点，逐节点各占一行会把工具输出区撑爆。
折叠只影响展示，状态本身一条不丢——最终结果表仍是全量。

排序规则：运行中的条目始终优先占位，然后是已结束项（完成/失败/跳过）。
因此「正在干什么」永远在最上面。

符号表（`runtime::progress::Board`）：

| 状态 | 符号 |
|---|---|
| `running` | ▶ |
| `done` | ✔ |
| `failed` | ✘ |
| `skipped` | ⊘ |
| `queued` | · |

状态板只在内容变化时推送一次（`take_if_changed`），避免每帧重复。

### 子 Agent 过程是流式的

`spawn` 层用 `spawn_reader_streaming` 逐块读取子进程 stdout，每读到数据就
回调一次；`tools` 层把回调内容压成「最后一行有效内容」写进状态板的 `note`。

所以并行执行时，界面能看到每个 Agent **此刻在做什么**：

```text
[coder] 3 个 · 运行 2 / 完成 1
▶ coder#impl-api — running · 正在写 src/plugin/dispatch.rs
▶ coder#impl-ui — running · 已定位 3 处调用点
✔ coder#impl-db — done · 迁移脚本已生成
```

没有这层流式读取，父进程只能等子进程退出才拿到输出，整个执行期间界面上
不会有任何新信息——这是「看不到过程」的根因。
节点完成采用**通道收取**而非顺序 `join`：任一个 Agent 一结束就立即刷新，
不会因为排在前面的节点跑得久而看不到后面已完成。

## 5. 为什么没有图形面板

三段尝试都卡在宿主限制上：

| 尝试 | 失败原因 |
|---|---|
| 面板读配置（`desktop.files.read`） | 面板能力白名单只含 `desktop.observe*` |
| `<script type="module">` | 宿主 iframe 为 `sandbox="allow-scripts"`，无 `allow-same-origin`，模块脚本不执行 |
| 往工具输出塞 JSON 标记由面板 `observeChat` 取回 | 依赖宿主暴露 tool partial，未验证成功 |

结论：失败面在宿主，不在本项目代码。因此面板下线，TUI 为唯一展示面。

## 6. 未来若要恢复图形面

前提是先实测宿主是否支持以下任一项，未验证前不写代码：

1. 面板可获得 `files.read` 或等价的数据通道；
2. `RuntimeActionId::UiComponent`（22）或 `UiNotify`（34）能否到达 Inspector 面板；
3. `sandbox` 是否加上 `allow-same-origin`。
