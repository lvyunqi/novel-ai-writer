use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::common::GenericResult;
use super::llm_shared::{normalize_chat_url, normalize_base_url, build_streaming_client, send_streaming_request};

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
pub async fn fetch_models(endpoint: String, api_key: String) -> Result<FetchModelsResult, String> {
    let base = normalize_base_url(&endpoint);
    let url = format!("{}/models", base);
    let client = reqwest::Client::new();

    match client
        .get(&url)
        .header("Authorization", format!("Bearer {}", api_key))
        .send()
        .await
    {
        Ok(response) => {
            let status = response.status();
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
        Err(e) => Ok(FetchModelsResult {
            success: false,
            models: vec![],
            error: Some(e.to_string()),
        }),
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
) -> Result<GenericResult, String> {
    let api_url = normalize_chat_url(&endpoint);
    eprintln!("[chat_stream] URL={}, model={}", api_url, model);

    let body = serde_json::json!({
        "model": model,
        "messages": messages,
        "temperature": temperature.unwrap_or(0.7),
        "max_tokens": max_tokens.unwrap_or(4096),
        "stream": true
    });

    let client = build_streaming_client()?;

    match send_streaming_request(&app, &client, &api_url, &api_key, &body).await {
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
