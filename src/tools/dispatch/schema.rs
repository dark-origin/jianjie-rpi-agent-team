//! `agent_dispatch` 的参数 schema 与描述。

use serde_json::{json, Value};

/// 参数 schema。
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "maxParallel": {
                "type": "integer",
                "minimum": 1,
                "maximum": 64,
                "description": "本波并发上限。缺省取 config.json 的 concurrency.maxParallel；超过 concurrency.hardLimit 时被夹到该值并在结果中回显说明。绝对上限 64。"
            }
        }
    })
}

/// 工具描述。
pub const DESCRIPTION: &str = "Run one wave of the task graph: every pending node whose dependencies are all done starts now, up to maxParallel at once. Newly unblocked nodes wait for the next call, so results can reshape the graph. A node without a passing expectFile/verify is recorded failed even if the child exited 0. Concurrency is configurable via config.json (concurrency.maxParallel / hardLimit) and is hard-capped at 64; each agent is a full subprocess, so raising it costs real memory.";
