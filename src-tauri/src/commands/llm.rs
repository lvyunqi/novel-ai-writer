use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::common::GenericResult;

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
    let mut api_endpoint = endpoint.trim_end_matches('/').to_string();

    if api_endpoint.ends_with("/chat/completions") {
        api_endpoint = api_endpoint.replace("/chat/completions", "");
    } else if api_endpoint.ends_with("/chat") {
        api_endpoint = api_endpoint.replace("/chat", "");
    }

    let url = format!("{}/models", api_endpoint);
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
    let mut api_url = endpoint.trim_end_matches('/').to_string();
    if !api_url.ends_with("/chat/completions") {
        if api_url.ends_with("/chat") {
            api_url = format!("{}/completions", api_url);
        } else {
            api_url = format!("{}/chat/completions", api_url);
        }
    }

    let body = serde_json::json!({
        "model": model,
        "messages": messages,
        "temperature": temperature.unwrap_or(0.7),
        "max_tokens": max_tokens.unwrap_or(4096),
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
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(format!("请求失败: {}", e)),
            });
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

    // 逐字节读取 SSE 流并解析 delta token
    let mut full_content = String::new();
    let mut stream = response.bytes_stream();
    use futures_util::StreamExt;
    let mut buffer = String::new();

    while let Some(chunk_result) = stream.next().await {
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
                            let _ = app.emit("chat-done", "ok");
                            return Ok(GenericResult {
                                success: true,
                                data: Some(full_content),
                                error: None,
                            });
                        }

                        if let Ok(json) = serde_json::from_str::<serde_json::Value>(data) {
                            if let Some(delta) = json
                                .get("choices")
                                .and_then(|c| c.get(0))
                                .and_then(|c| c.get("delta"))
                                .and_then(|d| d.get("content"))
                                .and_then(|c| c.as_str())
                            {
                                full_content.push_str(delta);
                                let _ = app.emit("chat-token", delta.to_string());
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let _ = app.emit("chat-done", format!("流读取错误: {}", e));
                return Ok(GenericResult {
                    success: false,
                    data: Some(full_content),
                    error: Some(format!("流中断: {}", e)),
                });
            }
        }
    }

    let _ = app.emit("chat-done", "ok");
    Ok(GenericResult {
        success: true,
        data: Some(full_content),
        error: None,
    })
}