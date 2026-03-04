use std::collections::HashMap;
use futures_util::StreamExt;
use tauri::Emitter;

use super::knowledge::search_knowledge;
use super::outline::load_outline;
use super::chapter::{list_chapters, read_chapter};
use super::summaries::{list_summaries, read_summary};

/// SSE 流式传输中的工具调用追踪器
#[derive(Default, Debug, Clone)]
pub struct ToolCallTracker {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// 单轮 SSE 流解析结果
pub struct StreamRoundResult {
    pub content: String,
    pub reasoning_content: String,
    pub tool_calls: Vec<ToolCallTracker>,
}

/// 规范化端点 URL，确保以 `/chat/completions` 结尾
pub fn normalize_chat_url(endpoint: &str) -> String {
    let url = endpoint.trim_end_matches('/').to_string();
    if url.ends_with("/chat/completions") {
        url
    } else {
        let base = url.strip_suffix("/chat").unwrap_or(&url);
        format!("{}/chat/completions", base)
    }
}

/// 规范化端点 URL 为基础地址（去除 `/chat/completions` 或 `/chat` 后缀）
pub fn normalize_base_url(endpoint: &str) -> String {
    let url = endpoint.trim_end_matches('/').to_string();
    if url.ends_with("/chat/completions") {
        url.replace("/chat/completions", "")
    } else if url.ends_with("/chat") {
        url.replace("/chat", "")
    } else {
        url
    }
}

/// 创建 300 秒超时的流式请求 HTTP 客户端
pub fn build_streaming_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))
}

/// 发送流式请求并解析 SSE 响应，通过 Tauri 事件逐 token 推送。
/// 返回累积的 content、reasoning_content 及工具调用列表。
pub async fn send_streaming_request(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
) -> Result<StreamRoundResult, String> {
    let response = client
        .post(api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(body)
        .send()
        .await
        .map_err(|e| format!("请求失败: {}", e))?;

    if !response.status().is_success() {
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        return Err(format!("API 错误 HTTP {}: {}", status, body_text));
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut tool_calls_map: HashMap<usize, ToolCallTracker> = HashMap::new();
    let mut content = String::new();
    let mut reasoning_content = String::new();

    let mut is_done = false;
    while let Some(chunk_result) = stream.next().await {
        if is_done { break; }
        match chunk_result {
            Ok(chunk) => {
                let text = String::from_utf8_lossy(&chunk);
                buffer.push_str(&text);

                while let Some(pos) = buffer.find('\n') {
                    let line = buffer[..pos].trim().to_string();
                    buffer = buffer[pos + 1..].to_string();

                    if line.starts_with("data: ") {
                        let data = &line[6..];
                        if data == "[DONE]" {
                            is_done = true;
                            break;
                        }

                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(data) {
                            if let Some(delta) = json.get("choices")
                                .and_then(|c| c.get(0))
                                .and_then(|c| c.get("delta"))
                            {
                                if let Some(r) = delta.get("reasoning_content").and_then(|r| r.as_str()) {
                                    reasoning_content.push_str(r);
                                    let _ = app.emit("chat-token", r.to_string());
                                }
                                if let Some(c) = delta.get("content").and_then(|c| c.as_str()) {
                                    content.push_str(c);
                                    let _ = app.emit("chat-token", c.to_string());
                                }
                                if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                                    for tc in tcs {
                                        let index = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                                        let entry = tool_calls_map.entry(index).or_insert_with(ToolCallTracker::default);
                                        if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                                            if entry.id.is_empty() { entry.id = id.to_string(); }
                                        }
                                        if let Some(func) = tc.get("function") {
                                            if let Some(name) = func.get("name").and_then(|n| n.as_str()) {
                                                if entry.name.is_empty() { entry.name = name.to_string(); }
                                            }
                                            if let Some(args) = func.get("arguments").and_then(|a| a.as_str()) {
                                                entry.arguments.push_str(args);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Err(e) => {
                return Err(format!("流中断: {}", e));
            }
        }
    }

    // 将 tool_calls_map 按索引排序转为 Vec
    let mut keys: Vec<usize> = tool_calls_map.keys().cloned().collect();
    keys.sort();
    let tool_calls: Vec<ToolCallTracker> = keys.into_iter()
        .map(|k| tool_calls_map.remove(&k).unwrap())
        .collect();

    Ok(StreamRoundResult { content, reasoning_content, tool_calls })
}

/// 构建包含 tool_calls 数组的 assistant 消息 JSON
pub fn build_assistant_tool_message(
    content: &str,
    reasoning_content: &str,
    tool_calls: &[ToolCallTracker],
) -> serde_json::Value {
    let mapped: Vec<serde_json::Value> = tool_calls.iter().map(|t| {
        serde_json::json!({
            "id": t.id,
            "type": "function",
            "function": {
                "name": t.name,
                "arguments": t.arguments
            }
        })
    }).collect();

    let mut msg = serde_json::json!({
        "role": "assistant",
        "content": if content.is_empty() { serde_json::json!("") } else { serde_json::json!(content) },
        "tool_calls": mapped
    });
    if !reasoning_content.is_empty() {
        msg["reasoning_content"] = serde_json::json!(reasoning_content);
    }
    msg
}

/// 构建标准 7 工具定义 JSON，通过 `think_desc` 参数化 think_out_loud 的描述
pub fn build_standard_tools(think_desc: &str) -> serde_json::Value {
    serde_json::json!([
        {
            "type": "function",
            "function": {
                "name": "search_knowledge",
                "description": "搜索或者查阅项目知识库中的设定（如人物、势力、世界观等）。如果不确定某个专有名词的意思或关联人物关系，请始终保持主动使用此工具检索。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "模糊搜索关键词（如角色名、势力名等）" },
                        "category": { "type": "string", "description": "限定分类（可选：characters, factions, locations, items, system_rules, worldview_elements, historical_events）" }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_outline",
                "description": "获取当前项目的整体卷章大纲（非正文，仅大纲和简介），常用于掌握后续情节走向或检索剧情关键点。",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_chapters",
                "description": "列出所有已写的章节文件名与卷名路径，用于在使用 read_chapter 时获取正确的路径参数。",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_chapter",
                "description": "读取某个已写章节的正文内容，常用于回顾前文最后发生的细节以保持剧情动作连贯无缝。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "volume": { "type": "string", "description": "卷文件夹名（如 Volume_1_卷名）" },
                        "filename": { "type": "string", "description": "章节文件名（含.md后缀）" }
                    },
                    "required": ["volume", "filename"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_arc_summaries",
                "description": "列出所有已生成的弧摘要（阶段性章节总结），每个摘要覆盖若干章的核心剧情。优先使用摘要而非逐章阅读全文，效率更高。",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_arc_summary",
                "description": "读取某份弧摘要的完整内容，包含该段章节的核心剧情、人物动态、伏笔线索等已提炼的精华信息。比逐章读取 read_chapter 更高效。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "summary_id": { "type": "string", "description": "摘要 ID（从 list_arc_summaries 获取）" }
                    },
                    "required": ["summary_id"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "think_out_loud",
                "description": think_desc,
                "parameters": {
                    "type": "object",
                    "properties": {
                        "thought": { "type": "string", "description": "你的内部思考内容和下一步计划" }
                    },
                    "required": ["thought"]
                }
            }
        }
    ])
}

/// 按工具名称执行调用，派发到对应的处理函数
pub async fn execute_tool(
    name: &str,
    args: &serde_json::Value,
    project_path: &str,
) -> String {
    match name {
        "search_knowledge" => {
            let query = args.get("query").and_then(|q| q.as_str()).unwrap_or("").to_string();
            let category = args.get("category").and_then(|c| c.as_str()).map(|c| c.to_string());
            match search_knowledge(project_path.to_string(), query, category).await {
                Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                Err(e) => format!("Error: {}", e)
            }
        },
        "get_outline" => {
            match load_outline(project_path.to_string()).await {
                Ok(res) => serde_json::to_string(&res.data).unwrap_or_else(|_| "[]".to_string()),
                Err(e) => format!("Error: {}", e)
            }
        },
        "list_chapters" => {
            match list_chapters(project_path.to_string()).await {
                Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                Err(e) => format!("Error: {}", e)
            }
        },
        "read_chapter" => {
            let volume = args.get("volume").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let filename = args.get("filename").and_then(|f| f.as_str()).unwrap_or("").to_string();
            match read_chapter(project_path.to_string(), volume, filename).await {
                Ok(res) => res.data.unwrap_or_default(),
                Err(e) => format!("Error: {}", e)
            }
        },
        "list_arc_summaries" => {
            match list_summaries(project_path.to_string()).await {
                Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                Err(e) => format!("Error: {}", e)
            }
        },
        "read_arc_summary" => {
            let sid = args.get("summary_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
            match read_summary(project_path.to_string(), sid).await {
                Ok(res) => res.data.unwrap_or_default(),
                Err(e) => format!("Error: {}", e)
            }
        },
        "think_out_loud" => {
            "Ack. Thought recorded. Please proceed with next tool or finish.".to_string()
        },
        _ => "Unknown tool".to_string()
    }
}
