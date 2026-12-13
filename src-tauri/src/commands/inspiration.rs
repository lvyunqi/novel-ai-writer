use serde::{Deserialize, Serialize};
use std::path::Path;

use super::common::GenericResult;
use super::llm_shared::{
    build_assistant_tool_message, build_chat_completion_body_with_capabilities,
    build_standard_tools, build_streaming_client, build_tool_result_message, execute_tool,
    normalize_chat_url, send_streaming_request_with_options, LlmDebugConfig,
    LlmProviderCapabilities, LlmProxyConfig, StreamEmitOptions, DEFAULT_LLM_MAX_TOKENS,
};
use super::stats::record_llm_token_usage;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct InspirationSession {
    pub id: String,
    pub title: String,
    pub messages: Vec<serde_json::Value>,
    pub updated_at: String,
}

fn get_inspiration_sessions_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path)
        .join("config")
        .join("inspiration_sessions.json")
}

#[tauri::command]
pub async fn load_inspiration_sessions(
    project_path: String,
) -> Result<Vec<InspirationSession>, String> {
    let path = get_inspiration_sessions_file(&project_path);
    if let Ok(content) = std::fs::read_to_string(&path) {
        serde_json::from_str(&content).map_err(|e| format!("解析会话历史失败: {}", e))
    } else {
        Ok(vec![])
    }
}

#[tauri::command]
pub async fn save_inspiration_sessions(
    project_path: String,
    sessions: Vec<InspirationSession>,
) -> Result<GenericResult, String> {
    let path = get_inspiration_sessions_file(&project_path);
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let json = serde_json::to_string_pretty(&sessions).map_err(|e| format!("序列化失败: {}", e))?;
    std::fs::write(&path, json).map_err(|e| format!("写入会话历史失败: {}", e))?;
    Ok(GenericResult {
        success: true,
        data: Some("已保存".to_string()),
        error: None,
    })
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
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    llm_debug_enabled: Option<bool>,
    llm_long_context_enabled: Option<bool>,
) -> Result<GenericResult, String> {
    use tauri::Emitter;
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let debug = LlmDebugConfig::new(llm_debug_enabled, "agent_chat");
    let mut messages = messages.clone();
    let rounds = max_tool_rounds.unwrap_or(5);
    // 长上下文只影响上下文包策略，输出预算统一由 max_tokens/设置页控制。
    let _ = llm_long_context_enabled;

    let tools = build_standard_tools(
        "在真正回答前，用于梳理思路、制定查阅计划或分析已有设定的内部思考通道。严禁输出给用户。",
        false,
        false,
    );

    let api_url = normalize_chat_url(&endpoint);
    let capabilities = LlmProviderCapabilities::detect(&endpoint, &model);
    eprintln!("[agent_chat] URL={}, model={}", api_url, model);
    let client = build_streaming_client(&proxy_config)?;
    let mut final_content = String::new();

    for _round in 0..rounds {
        let mut body = build_chat_completion_body_with_capabilities(
            model.clone(),
            serde_json::json!(messages.clone()),
            temperature.unwrap_or(0.8),
            max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS),
            true,
            None,
            capabilities,
        );
        body["tools"] = tools.clone();

        let result = match send_streaming_request_with_options(
            &app,
            &client,
            &api_url,
            &api_key,
            &body,
            StreamEmitOptions {
                emit_content: true,
                emit_reasoning: true,
                debug: debug.clone(),
                run_emitter: None,
                cancellation: None,
                request_id: None,
            },
        )
        .await
        {
            Ok(r) => {
                if let Some(usage) = &r.usage {
                    let _ = record_llm_token_usage(&project_path, usage);
                }
                r
            }
            Err(e) => {
                let _ = app.emit("chat-done", e.clone());
                return Ok(GenericResult {
                    success: false,
                    data: None,
                    error: Some(e),
                });
            }
        };

        final_content.push_str(&result.content);

        if result.tool_calls.is_empty() {
            let _ = app.emit("chat-done", "ok");
            return Ok(GenericResult {
                success: true,
                data: Some(final_content),
                error: None,
            });
        }

        messages.push(build_assistant_tool_message(
            &result.content,
            &result.reasoning_content,
            &result.tool_calls,
            capabilities.preserve_reasoning_content,
        ));

        for t in &result.tool_calls {
            let args: serde_json::Value =
                serde_json::from_str(&t.arguments).unwrap_or(serde_json::json!({}));

            let friendly_msg = match t.name.as_str() {
                "search_knowledge" => format!(
                    "📚 正在查阅知识库关键词: {}",
                    args.get("query").and_then(|q| q.as_str()).unwrap_or("未知")
                ),
                "get_outline" => "📋 正在调阅整本小说大纲...".to_string(),
                "list_chapters" => "📁 正在检索章节列表...".to_string(),
                "read_chapter" => format!(
                    "📖 正在阅读章节: {}",
                    args.get("filename")
                        .and_then(|f| f.as_str())
                        .unwrap_or("未知")
                ),
                "list_arc_summaries" => "📑 正在查看剧情简報列表...".to_string(),
                "read_arc_summary" => "📝 正在阅读选定的剧情弧摘要...".to_string(),
                "think_out_loud" => format!(
                    "🧠 AI 思考中: {}",
                    args.get("thought")
                        .and_then(|t| t.as_str())
                        .unwrap_or("正在思考...")
                ),
                "get_character_profile" => format!(
                    "📋 正在调阅角色档案: {}",
                    args.get("name").and_then(|n| n.as_str()).unwrap_or("未知")
                ),
                "get_character_state" => format!(
                    "📊 正在查看角色状态: {}",
                    args.get("name").and_then(|n| n.as_str()).unwrap_or("未知")
                ),
                "get_character_relationships" => format!(
                    "🔗 正在检索角色关系: {}",
                    args.get("name").and_then(|n| n.as_str()).unwrap_or("未知")
                ),
                "get_active_plot_threads" => "🧩 正在检索活跃伏笔线索...".to_string(),
                "get_timeline" => "⏰ 正在调阅故事时间线...".to_string(),
                _ => format!("⚙️ 执行工具: {}", t.name),
            };
            let _ = app.emit("agent-action", friendly_msg);

            let tool_result = execute_tool(&t.name, &args, &project_path).await;

            messages.push(build_tool_result_message(&t.id, tool_result));
        }
    }

    let _ = app.emit("chat-done", "Max rounds reached");
    let history_json = serde_json::to_string(&messages).unwrap_or_default();
    Ok(GenericResult {
        success: true,
        data: Some(history_json),
        error: None,
    })
}
