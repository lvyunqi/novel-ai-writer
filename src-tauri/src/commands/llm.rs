use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::common::GenericResult;
use super::llm_shared::{
    build_chat_completion_body, build_http_client, build_streaming_client, emit_llm_debug_log,
    normalize_chat_url, normalize_openai_compatible_endpoint, send_streaming_request_with_options,
    LlmDebugConfig, LlmProxyConfig, StreamEmitOptions,
};

/// 获取可用模型列表的结果
#[derive(Serialize, Deserialize, Debug)]
pub struct FetchModelsResult {
    pub success: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// 聊天消息结构
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// 获取可用模型列表
#[tauri::command]
pub async fn fetch_models(
    app: tauri::AppHandle,
    endpoint: String,
    api_key: String,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    llm_debug_enabled: Option<bool>,
) -> Result<FetchModelsResult, String> {
    let endpoint = normalize_openai_compatible_endpoint(&endpoint);
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let debug = LlmDebugConfig::new(llm_debug_enabled, "fetch_models");
    let client = build_http_client(Some(std::time::Duration::from_secs(60)), &proxy_config)?;
    let started_at = std::time::Instant::now();

    emit_llm_debug_log(
        &app,
        &debug,
        "request",
        "GET",
        &endpoint.models_url,
        None,
        None,
        None,
        None,
    );

    match client
        .get(&endpoint.models_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
            emit_llm_debug_log(
                &app,
                &debug,
                "response",
                "GET",
                &endpoint.models_url,
                None,
                Some(status.as_u16()),
                Some(started_at.elapsed().as_millis()),
                None,
            );
            if status.is_success() {
                if let Ok(json) = response.json::<serde_json::Value>().await {
                    if let Some(data) = json.get("data").and_then(|d| d.as_array()) {
                        let mut models: Vec<String> = data
                            .iter()
                            .filter_map(|m| {
                                m.get("id")
                                    .and_then(|id| id.as_str())
                                    .map(|s| s.to_string())
                            })
                            .collect();
                        models.sort();
                        return Ok(FetchModelsResult {
                            success: true,
                            models,
                            error: None,
                        });
                    }
                }
            }
            Ok(FetchModelsResult {
                success: false,
                models: vec![],
                error: Some(format!("HTTP Error: {}", status)),
            })
        }
        Err(e) => {
            emit_llm_debug_log(
                &app,
                &debug,
                "error",
                "GET",
                &endpoint.models_url,
                None,
                None,
                Some(started_at.elapsed().as_millis()),
                Some(serde_json::json!({ "error": e.to_string() })),
            );
            Ok(FetchModelsResult {
                success: false,
                models: vec![],
                error: Some(e.to_string()),
            })
        }
    }
}

/// 流式聊天请求 — 通过 Tauri Event 向前端逐 token 推送
#[tauri::command]
pub async fn chat_stream(
    app: tauri::AppHandle,
    endpoint: String,
    api_key: String,
    model: String,
    messages: Vec<ChatMessage>,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    llm_debug_enabled: Option<bool>,
    llm_long_context_enabled: Option<bool>,
) -> Result<GenericResult, String> {
    let api_url = normalize_chat_url(&endpoint);
    eprintln!("[chat_stream] URL={}, model={}", api_url, model);
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let default_max_tokens = if llm_long_context_enabled.unwrap_or(false) {
        32768
    } else {
        4096
    };

    let body = build_chat_completion_body(
        model,
        serde_json::json!(messages),
        temperature.unwrap_or(0.7),
        max_tokens.unwrap_or(default_max_tokens),
        true,
        None,
    );

    let client = build_streaming_client(&proxy_config)?;

    match send_streaming_request_with_options(
        &app,
        &client,
        &api_url,
        &api_key,
        &body,
        StreamEmitOptions {
            emit_content: true,
            emit_reasoning: true,
            debug: LlmDebugConfig::new(llm_debug_enabled, "chat_stream"),
        },
    )
    .await
    {
        Ok(result) => {
            let _ = app.emit("chat-done", "ok");
            Ok(GenericResult {
                success: true,
                data: Some(result.content),
                error: None,
            })
        }
        Err(e) => {
            let _ = app.emit("chat-done", e.clone());
            Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
            })
        }
    }
}
