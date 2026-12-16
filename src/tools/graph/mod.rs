//! 任务图工具：查看、建图、改图、导出、加载、清空。
//!
//! # 为什么合成一个工具
//!
//! 这个扩展的核心数据就是「任务图」，所有图操作本来是一件事的六个侧面。
//! 早先拆成 `agent_plan`（编辑）+ 三个 `agent_graph_*`（边界），结果是：
//!
//! - `agent_plan set` 与 `agent_graph_load` 都在「替换整图」，语义同族却分属两个工具
//! - 调用方要先判断「这算编辑还是算管理」，而这个区分本身没有意义
//!
//! 合并为 `agent_graph` 后，六个 action 都是对同一份数据的操作。
//!
//! # action 一览
//!
//! | action | 作用 | 是否改变图 | 波次运行时 |
//! |---|---|---|---|
//! | `show` | 输出节点表格 | 否 | 允许 |
//! | `set` | 用参数替换整图 | 是 | 拒绝 |
//! | `update` | 局部增删改 | 是 | 拒绝 |
//! | `load` | 从文件替换整图 | 是 | 拒绝 |
//! | `clear` | 清空 | 是 | 拒绝 |
//!
//! # `path` 的双重语义（唯一需要注意的地方）
//!
//! | action | `path` 的含义 | 必填 |
//! |---|---|---|
//! | `load` | **输入**路径 | **是** |
//!
//! 两者在错误信息里分别说明，不会混淆。

pub mod edit;
pub mod io;
pub mod schema;

use serde_json::Value;

use crate::tools::utils::params::str_field;

/// 统一入口：按 `action` 分发。
pub fn run(params: &Value) -> Result<String, String> {
    let action = str_field(params, "action").unwrap_or("show");
    match action {
        "show" => edit::show(params),
        "set" => edit::set(params),
        "update" => edit::update(params),
        "load" => io::load(params),
        "clear" => io::clear(params),
        other => Err(format!(
            "未知 action `{other}`，可用：show / set / update / load / clear"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 未知 action 必须给出全部可用值，而不是只报「未知」。
    #[test]
    fn unknown_action_lists_all_choices() {
        let err = run(&json!({ "action": "bogus" })).unwrap_err();
        for name in ["show", "set", "update", "load", "clear"] {
            assert!(err.contains(name), "错误信息缺少 `{name}`：{err}");
        }
    }

    /// 缺省 action 应为 show（与合并前一致）。
    #[test]
    fn default_action_is_show() {
        // show 不依赖参数，空对象也应能走通（图可能为空）。
        let out = run(&json!({}));
        assert!(out.is_ok(), "缺省 show 应成功：{:?}", out.err());
    }
}
