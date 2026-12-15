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

## 2. `/agents`

```text
/agents          全部（模式段 + 角色段）
/agents modes    仅模式
/agents roles    仅角色
```

输出为 Markdown 表格，两段同源（`catalog::build`）：

- 模式段：`模式 | 标签 | 说明 | 工具 | 可派发 | 标记 | 来源`
- 角色段：`角色 | 说明 | 模型 | 工具 | 轮数 | 超时 | 来源`

### 为什么它会被渲染成表格而不是纯文本

TUI 默认把工具正文当作纯文本打印，`| a | b |` 与 `###` 会原样出现。要启用
markdown 渲染，结果 JSON 必须带标记：

```json
{
  "content": [{ "text": "| 模式 | 标签 |\n|---|---|\n..." }],
  "details": { "markdown": true }
}
```

本扩展所有工具结果都经 `tools::payload()` 统一注入该标记（`src/tools/mod.rs`）：

- 对象型 `details` → 追加 `markdown: true`，原有字段全部保留；
- 非对象 `details`（含 `Null`）→ 替换为 `{ "markdown": true }`，不丢标记。

`domain::mode::tools` 的结果也复用同一函数，避免两处逻辑漂移。
漏掉这个标记的后果就是表格退化为纯文本——曾被当成真实缺陷修复过。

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
状态写入会话分支的 custom entry（`customType = "agent-mode"`），
靠 `SessionStart` / `SessionTree` 重放恢复。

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
