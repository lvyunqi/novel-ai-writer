use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::agent_runtime::AgentManager;
use super::common::GenericResult;
use super::llm_shared::{
    build_chat_completion_body, build_http_client, build_responses_body, build_streaming_client,
    emit_llm_debug_log, normalize_chat_url, normalize_openai_compatible_endpoint,
    normalize_responses_url, send_responses_streaming_request_with_options,
    send_streaming_request_with_options, LlmDebugConfig, LlmProxyConfig, StreamEmitOptions,
    DEFAULT_LLM_MAX_TOKENS,
};
use super::stats::record_llm_token_usage;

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
    manager: tauri::State<'_, AgentManager>,
    app: tauri::AppHandle,
    project_path: Option<String>,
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
    llm_api_protocol: Option<String>,
    request_id: Option<String>,
    emit_content: Option<bool>,
    include_usage: Option<bool>,
) -> Result<GenericResult, String> {
    let use_responses_api = llm_api_protocol
        .as_deref()
        .map(|protocol| protocol.eq_ignore_ascii_case("responses"))
        .unwrap_or(false);
    let api_url = if use_responses_api {
        normalize_responses_url(&endpoint)
    } else {
        normalize_chat_url(&endpoint)
    };
    eprintln!(
        "[chat_stream] URL={}, model={}, protocol={}",
        api_url,
        model,
        if use_responses_api {
            "responses"
        } else {
            "chat_completions"
        }
    );
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    // 长上下文只影响上下文包策略，输出预算统一由 max_tokens/设置页控制。
    let _ = llm_long_context_enabled;
    let max_tokens = max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS);

    let body = if use_responses_api {
        build_responses_body(model, serde_json::json!(messages), max_tokens, true)
    } else {
        build_chat_completion_body(
            model,
            serde_json::json!(messages),
            temperature.unwrap_or(0.7),
            max_tokens,
            true,
            None,
        )
    };

    let client = build_streaming_client(&proxy_config)?;

    // Keep a cancellable request handle only while the stream is active.
    // Outline responses do not need a second copy in the writing replay buffer.
    let guard = request_id
        .clone()
        .map(|id| manager.register_run(id))
        .transpose()?;
    let emit_options = StreamEmitOptions {
        emit_content: emit_content.unwrap_or(true),
        emit_reasoning: request_id.is_none(),
        debug: LlmDebugConfig::new(llm_debug_enabled, "chat_stream"),
        run_emitter: None,
        cancellation: guard.as_ref().map(|request| request.cancellation()),
        request_id: request_id.clone(),
    };
    let stream_result = if use_responses_api {
        send_responses_streaming_request_with_options(
            &app,
            &client,
            &api_url,
            &api_key,
            &body,
            emit_options,
        )
        .await
    } else {
        send_streaming_request_with_options(&app, &client, &api_url, &api_key, &body, emit_options)
            .await
    };

    match stream_result {
        Ok(result) => {
            if let (Some(project_path), Some(usage)) =
                (project_path.as_deref(), result.usage.as_ref())
            {
                let _ = record_llm_token_usage(project_path, usage);
            }
            if let Some(request_id) = &request_id {
                let _ = app.emit(
                    "chat-done",
                    serde_json::json!({ "request_id": request_id, "status": "ok" }),
                );
            } else {
                let _ = app.emit("chat-done", "ok");
            }
            Ok(GenericResult {
                success: true,
                data: Some(if include_usage.unwrap_or(false) {
                    serde_json::json!({
                        "content": result.content,
                        "total_tokens": result.usage.as_ref().map(|usage| usage.total_tokens)
                    })
                    .to_string()
                } else {
                    result.content
                }),
                error: None,
            })
        }
        Err(e) => {
            if let Some(request_id) = &request_id {
                let _ = app.emit(
                    "chat-done",
                    serde_json::json!({ "request_id": request_id, "status": "error", "error": e }),
                );
            } else {
                let _ = app.emit("chat-done", e.clone());
            }
            Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
            })
        }
    }
}
