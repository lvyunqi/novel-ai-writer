use serde::{Deserialize, Serialize};
use std::path::Path;

use super::common::GenericResult;
use super::knowledge::search_knowledge;
use super::outline::load_outline;
use super::chapter::{list_chapters, read_chapter};
use super::summaries::{list_summaries, read_summary};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InspirationSession {
    pub id: String,
    pub title: String,
    pub messages: Vec<serde_json::Value>,
    pub updated_at: String,
}

fn get_inspiration_sessions_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path).join("config").join("inspiration_sessions.json")
}

#[tauri::command]
pub async fn load_inspiration_sessions(project_path: String) -> Result<Vec<InspirationSession>, String> {
    let path = get_inspiration_sessions_file(&project_path);
    if let Ok(content) = std::fs::read_to_string(&path) {
        serde_json::from_str(&content).map_err(|e| format!("解析会话历史失败: {}", e))
    } else {
        Ok(vec![])
    }
}

#[tauri::command]
pub async fn save_inspiration_sessions(project_path: String, sessions: Vec<InspirationSession>) -> Result<GenericResult, String> {
    let path = get_inspiration_sessions_file(&project_path);
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let json = serde_json::to_string_pretty(&sessions).map_err(|e| format!("序列化失败: {}", e))?;
    std::fs::write(&path, json).map_err(|e| format!("写入会话历史失败: {}", e))?;
    Ok(GenericResult { success: true, data: Some("已保存".to_string()), error: None })
}

#[derive(Default, Debug, Clone)]
struct ToolCallTracker {
    id: String,
    name: String,
    arguments: String,
}

/// 具备工具调用能力的灵感聊天 Agent
#[tauri::command]
pub async fn agent_chat(
    app: tauri::AppHandle,
    project_path: String,
    endpoint: String,
    api_key: String,
    model: String,
    messages: Vec<serde_json::Value>,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    max_tool_rounds: Option<u32>,
) -> Result<GenericResult, String> {
    use tauri::Emitter;
    let mut messages = messages.clone();
    let rounds = max_tool_rounds.unwrap_or(5);

    // 仅挂载查询类工具
    let tools = serde_json::json!([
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
                "parameters": {
                    "type": "object",
                    "properties": {}
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_chapters",
                "description": "列出所有已写的章节文件名与卷名路径，用于在使用 read_chapter 时获取正确的路径参数。",
                "parameters": {
                    "type": "object",
                    "properties": {}
                }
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
                "parameters": {
                    "type": "object",
                    "properties": {}
                }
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
                "description": "在真正回答前，用于梳理思路、制定查阅计划或分析已有设定的内部思考通道。严禁输出给用户。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "thought": { "type": "string", "description": "你的内部思考内容和下一步计划" }
                    },
                    "required": ["thought"]
                }
            }
        }
    ]);

    let mut final_content = String::new();

    for _round in 0..rounds {
        let mut api_url = endpoint.trim_end_matches('/').to_string();
        if !api_url.ends_with("/chat/completions") {
            api_url = format!("{}/chat/completions", api_url.strip_suffix("/chat").unwrap_or(&api_url));
        }

        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "temperature": temperature.unwrap_or(0.8),
            "max_tokens": max_tokens.unwrap_or(2048),
            "stream": true
        });

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))?;

        let response = match client
            .post(&api_url)
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                let _ = app.emit("chat-done", format!("连接失败: {}", e));
                return Ok(GenericResult { success: false, data: None, error: Some(format!("请求失败: {}", e)) });
            }
        };

        if !response.status().is_success() {
            let status = response.status();
            let body_text = response.text().await.unwrap_or_default();
            let _ = app.emit("chat-done", format!("HTTP {}: {}", status, body_text));
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(format!("API 错误 HTTP {}: {}", status, body_text)),
            });
        }

        use futures_util::StreamExt;
        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut tool_calls_map: std::collections::HashMap<usize, ToolCallTracker> = std::collections::HashMap::new();
        let mut round_content = String::new();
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
                                if let Some(delta) = json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("delta")) {
                                    if let Some(reasoning) = delta.get("reasoning_content").and_then(|r| r.as_str()) {
                                        reasoning_content.push_str(reasoning);
                                        let _ = app.emit("chat-token", reasoning.to_string());
                                    }
                                    if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                        round_content.push_str(content);
                                        let _ = app.emit("chat-token", content.to_string());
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
                    let _ = app.emit("chat-done", format!("流中断: {}", e));
                    return Ok(GenericResult { success: false, data: None, error: Some(format!("流中断: {}", e)) });
                }
            }
        }

        final_content.push_str(&round_content);

        if tool_calls_map.is_empty() {
            let _ = app.emit("chat-done", "ok");
            return Ok(GenericResult { success: true, data: Some(final_content), error: None });
        } else {
            let mut mapped_tool_calls = Vec::new();
            let mut keys: Vec<usize> = tool_calls_map.keys().cloned().collect();
            keys.sort();
            for k in &keys {
                let t = &tool_calls_map[k];
                mapped_tool_calls.push(serde_json::json!({
                    "id": t.id,
                    "type": "function",
                    "function": { "name": t.name, "arguments": t.arguments }
                }));
            }
            let mut assistant_msg = serde_json::json!({
                "role": "assistant",
                "content": if round_content.is_empty() { serde_json::json!("") } else { serde_json::json!(round_content) },
                "tool_calls": mapped_tool_calls
            });
            if !reasoning_content.is_empty() {
                assistant_msg["reasoning_content"] = serde_json::json!(reasoning_content);
            }
            messages.push(assistant_msg);

            for k in keys {
                let t = &tool_calls_map[&k];
                let args: serde_json::Value = serde_json::from_str(&t.arguments).unwrap_or(serde_json::json!({}));
                let friendly_msg = match t.name.as_str() {
                    "search_knowledge" => format!("📚 正在查阅知识库关键词: {}", args.get("query").and_then(|q| q.as_str()).unwrap_or("未知")),
                    "get_outline" => "📋 正在调阅整本小说大纲...".to_string(),
                    "list_chapters" => "📁 正在检索章节列表...".to_string(),
                    "read_chapter" => format!("📖 正在阅读章节: {}", args.get("filename").and_then(|f| f.as_str()).unwrap_or("未知")),
                    "list_arc_summaries" => "📑 正在查看剧情简報列表...".to_string(),
                    "read_arc_summary" => "📝 正在阅读选定的剧情弧摘要...".to_string(),
                    "think_out_loud" => format!("🧠 AI 思考中: {}", args.get("thought").and_then(|t| t.as_str()).unwrap_or("正在思考...")),
                    _ => format!("⚙️ 执行工具: {}", t.name)
                };
                let _ = app.emit("agent-action", friendly_msg);

                let result = match t.name.as_str() {
                    "search_knowledge" => {
                        let q = args.get("query").and_then(|q| q.as_str()).unwrap_or("").to_string();
                        let cat = args.get("category").and_then(|c| c.as_str()).map(|c| c.to_string());
                        match search_knowledge(project_path.clone(), q, cat).await {
                            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "get_outline" => {
                        match load_outline(project_path.clone()).await {
                            Ok(res) => serde_json::to_string(&res.data).unwrap_or_else(|_| "[]".to_string()),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "list_chapters" => {
                        match list_chapters(project_path.clone()).await {
                            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "read_chapter" => {
                        let vol = args.get("volume").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let fname = args.get("filename").and_then(|f| f.as_str()).unwrap_or("").to_string();
                        match read_chapter(project_path.clone(), vol, fname).await {
                            Ok(res) => res.data.unwrap_or_default(),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "list_arc_summaries" => {
                        match list_summaries(project_path.clone()).await {
                            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "read_arc_summary" => {
                        let sid = args.get("summary_id").and_then(|f| f.as_str()).unwrap_or("").to_string();
                        match read_summary(project_path.clone(), sid).await {
                            Ok(res) => res.data.unwrap_or_default(),
                            Err(e) => format!("Error: {}", e)
                        }
                    },
                    "think_out_loud" => "Thought recorded.".to_string(),
                    _ => "Unknown tool".to_string()
                };
                messages.push(serde_json::json!({
                    "tool_call_id": t.id,
                    "role": "tool",
                    "name": t.name,
                    "content": result
                }));
            }
        }
    }
    let _ = app.emit("chat-done", "Max rounds reached");
    let history_json = serde_json::to_string(&messages).unwrap_or_default();
    Ok(GenericResult { success: true, data: Some(history_json), error: None })
}