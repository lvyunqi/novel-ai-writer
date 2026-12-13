use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;
use tauri::Emitter;

use super::agent_context::{prepare_chapter_context, ChapterContextRequest};
use super::agent_runtime::{AgentCancellation, AgentRunEmitter};
use super::chapter::{list_chapters, read_chapter};
use super::character_state::{get_latest_character_state, read_all_character_states};
use super::knowledge::{read_all_knowledge_entries, search_knowledge};
use super::novel_search::search_novel_text;
use super::outline::load_outline;
use super::summaries::{list_summaries, read_summary};

pub const DEFAULT_LLM_MAX_TOKENS: u32 = 32000;

/// Incrementally decodes UTF-8 byte chunks from SSE streams.
///
/// Network chunks may split a Chinese character in the middle. Decoding each
/// chunk with `from_utf8_lossy` would permanently inject `�`; this decoder
/// carries incomplete trailing bytes into the next chunk instead.
#[derive(Debug, Default, Clone)]
pub struct StreamingUtf8Decoder {
    pending: Vec<u8>,
}

impl StreamingUtf8Decoder {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<String, String> {
        if chunk.is_empty() {
            return Ok(String::new());
        }

        let mut bytes = Vec::with_capacity(self.pending.len() + chunk.len());
        bytes.extend_from_slice(&self.pending);
        bytes.extend_from_slice(chunk);
        self.pending.clear();

        match std::str::from_utf8(&bytes) {
            Ok(text) => Ok(text.to_string()),
            Err(err) => {
                let valid_up_to = err.valid_up_to();
                let mut decoded = String::new();
                if valid_up_to > 0 {
                    decoded.push_str(
                        std::str::from_utf8(&bytes[..valid_up_to])
                            .map_err(|e| format!("valid prefix decode failed: {}", e))?,
                    );
                }

                if err.error_len().is_none() {
                    self.pending.extend_from_slice(&bytes[valid_up_to..]);
                    Ok(decoded)
                } else {
                    let invalid_len = err.error_len().unwrap_or(1);
                    let preview_end = (valid_up_to + invalid_len + 8).min(bytes.len());
                    Err(format!(
                        "invalid UTF-8 at byte {}, bytes={:?}",
                        valid_up_to,
                        &bytes[valid_up_to..preview_end]
                    ))
                }
            }
        }
    }

    pub fn finish(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        match std::str::from_utf8(&pending) {
            Ok(_) => Ok(()),
            Err(err) => Err(format!(
                "stream ended with incomplete UTF-8 sequence at byte {}",
                err.valid_up_to()
            )),
        }
    }
}

/// OpenAI-compatible 服务端点的规范化结果。
///
/// 当前只支持 OpenAI Chat Completions 兼容协议；Anthropic native Messages API
/// 的鉴权、路径和流式事件都不同，后续应作为独立 provider 适配器接入。
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleEndpoint {
    pub chat_url: String,
    pub responses_url: String,
    pub models_url: String,
}

/// LLM HTTP 请求代理配置。
///
/// 当前代理配置由前端设置页持久化，并随每次模型请求传入后端；仅影响应用内部
/// 的模型/API HTTP 请求，不修改系统代理环境。
#[derive(Debug, Clone)]
pub struct LlmProxyConfig {
    pub enabled: bool,
    pub url: Option<String>,
}

impl LlmProxyConfig {
    pub fn new(enabled: Option<bool>, url: Option<String>) -> Self {
        Self {
            enabled: enabled.unwrap_or(false),
            url: url.and_then(|u| {
                let trimmed = u.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed)
                }
            }),
        }
    }
}

/// 后端按端点和模型名推断的兼容能力，用于避免把新字段发送给不支持的服务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LlmProviderFlavor {
    OpenAi,
    DeepSeek,
    Qwen,
    MiniMax,
    Kimi,
    XAi,
    OpenAiCompatible,
}

/// Chat Completions 工具调用能力表。
#[derive(Debug, Clone, Copy)]
pub struct LlmProviderCapabilities {
    pub flavor: LlmProviderFlavor,
    pub supports_tools: bool,
    pub strict_tools: bool,
    pub supports_tool_choice: bool,
    pub supports_named_tool_choice: bool,
    pub supports_parallel_tool_calls: bool,
    pub omit_temperature: bool,
    pub uses_max_completion_tokens: bool,
    pub preserve_reasoning_content: bool,
}

impl LlmProviderCapabilities {
    /// DeepSeek reasoner 官方文档标注不支持 Function Calling，且 temperature 等参数无效。
    pub fn detect(endpoint: &str, model: &str) -> Self {
        let endpoint_lower = endpoint.to_lowercase();
        let model_lower = model.to_lowercase();
        let is_deepseek = endpoint_lower.contains("deepseek") || model_lower.contains("deepseek");
        let is_deepseek_beta = endpoint_lower.contains("api.deepseek.com/beta")
            || endpoint_lower.contains("deepseek.com/beta");
        let is_qwen = endpoint_lower.contains("dashscope")
            || endpoint_lower.contains("aliyuncs.com")
            || endpoint_lower.contains("alibabacloud")
            || model_lower.contains("qwen")
            || model_lower.starts_with("qwq");
        let is_minimax = endpoint_lower.contains("minimax")
            || endpoint_lower.contains("minimaxi")
            || model_lower.contains("minimax");
        let is_kimi = endpoint_lower.contains("moonshot")
            || endpoint_lower.contains("kimi.ai")
            || model_lower.contains("moonshot")
            || model_lower.contains("kimi");
        let is_xai = endpoint_lower.contains("api.x.ai")
            || endpoint_lower.contains("x.ai")
            || endpoint_lower.contains("xai")
            || model_lower.starts_with("grok");
        let is_openai_endpoint = endpoint_lower.contains("openai.com");
        let is_openai_reasoning_model = model_lower.starts_with("o1")
            || model_lower.starts_with("o3")
            || model_lower.starts_with("o4")
            || model_lower.starts_with("gpt-5");
        let is_openai_family_model = model_lower.starts_with("gpt-") || is_openai_reasoning_model;
        let is_openai = is_openai_endpoint || (endpoint_lower.is_empty() && is_openai_family_model);
        let is_deepseek_reasoner = model_lower.contains("deepseek-reasoner")
            || model_lower.contains("deepseek-r1")
            || model_lower.starts_with("r1");

        if is_deepseek_reasoner {
            return Self {
                flavor: LlmProviderFlavor::DeepSeek,
                supports_tools: false,
                strict_tools: false,
                supports_tool_choice: false,
                supports_named_tool_choice: false,
                supports_parallel_tool_calls: false,
                omit_temperature: true,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: false,
            };
        }

        if is_deepseek {
            return Self {
                flavor: LlmProviderFlavor::DeepSeek,
                supports_tools: true,
                strict_tools: is_deepseek_beta,
                supports_tool_choice: false,
                supports_named_tool_choice: false,
                supports_parallel_tool_calls: false,
                omit_temperature: false,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: false,
            };
        }

        if is_qwen {
            return Self {
                flavor: LlmProviderFlavor::Qwen,
                supports_tools: true,
                strict_tools: false,
                supports_tool_choice: true,
                supports_named_tool_choice: false,
                supports_parallel_tool_calls: true,
                omit_temperature: false,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: true,
            };
        }

        if is_minimax {
            return Self {
                flavor: LlmProviderFlavor::MiniMax,
                supports_tools: true,
                strict_tools: false,
                supports_tool_choice: false,
                supports_named_tool_choice: false,
                supports_parallel_tool_calls: false,
                omit_temperature: false,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: true,
            };
        }

        if is_kimi {
            return Self {
                flavor: LlmProviderFlavor::Kimi,
                supports_tools: true,
                strict_tools: false,
                supports_tool_choice: true,
                supports_named_tool_choice: false,
                supports_parallel_tool_calls: false,
                omit_temperature: false,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: true,
            };
        }

        if is_xai {
            return Self {
                flavor: LlmProviderFlavor::XAi,
                supports_tools: true,
                strict_tools: false,
                supports_tool_choice: true,
                supports_named_tool_choice: true,
                supports_parallel_tool_calls: true,
                omit_temperature: false,
                uses_max_completion_tokens: false,
                preserve_reasoning_content: false,
            };
        }

        if is_openai {
            return Self {
                flavor: LlmProviderFlavor::OpenAi,
                supports_tools: true,
                strict_tools: true,
                supports_tool_choice: true,
                supports_named_tool_choice: true,
                supports_parallel_tool_calls: true,
                omit_temperature: is_openai_reasoning_model,
                uses_max_completion_tokens: is_openai_reasoning_model,
                preserve_reasoning_content: false,
            };
        }

        Self {
            flavor: LlmProviderFlavor::OpenAiCompatible,
            supports_tools: true,
            strict_tools: false,
            supports_tool_choice: false,
            supports_named_tool_choice: false,
            supports_parallel_tool_calls: false,
            omit_temperature: false,
            uses_max_completion_tokens: false,
            preserve_reasoning_content: false,
        }
    }
}

/// 解析 API 错误响应并通过 `llm-error` 事件推送给前端展示
pub fn emit_llm_error(app: &tauri::AppHandle, raw_error: &str) {
    // 尝试从错误文本中提取 JSON error.message
    let message = if let Some(json_start) = raw_error.find('{') {
        let json_str = &raw_error[json_start..];
        serde_json::from_str::<serde_json::Value>(json_str)
            .ok()
            .and_then(|json| {
                json.get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| raw_error.to_string())
    } else {
        raw_error.to_string()
    };
    let _ = app.emit("llm-error", message);
}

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
    pub usage: Option<LlmTokenUsage>,
}

/// 单次模型请求的 Token 消耗和上下文缓存命中情况。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct LlmTokenUsage {
    pub provider: String,
    pub model: String,
    pub label: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    pub cached_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
    pub cache_miss_tokens: u64,
    pub reasoning_tokens: u64,
    pub created_at: String,
}

impl LlmProviderFlavor {
    pub fn as_str(self) -> &'static str {
        match self {
            LlmProviderFlavor::OpenAi => "openai",
            LlmProviderFlavor::DeepSeek => "deepseek",
            LlmProviderFlavor::Qwen => "qwen",
            LlmProviderFlavor::MiniMax => "minimax",
            LlmProviderFlavor::Kimi => "kimi",
            LlmProviderFlavor::XAi => "xai",
            LlmProviderFlavor::OpenAiCompatible => "openai_compatible",
        }
    }
}

/// 模型请求调试配置。默认关闭；开启后仅向前端事件发送日志，不写入磁盘。
#[derive(Debug, Clone)]
pub struct LlmDebugConfig {
    pub enabled: bool,
    pub label: String,
}

impl LlmDebugConfig {
    pub fn new(enabled: Option<bool>, label: impl Into<String>) -> Self {
        Self {
            enabled: enabled.unwrap_or(false),
            label: label.into(),
        }
    }

    pub fn disabled() -> Self {
        Self {
            enabled: false,
            label: String::new(),
        }
    }
}

fn redact_url(raw_url: &str) -> String {
    let Some((base, query)) = raw_url.split_once('?') else {
        return raw_url.to_string();
    };
    let redacted_query = query
        .split('&')
        .map(|part| {
            let key = part.split('=').next().unwrap_or("");
            let key_lower = key.to_ascii_lowercase();
            if key_lower.contains("key")
                || key_lower.contains("token")
                || key_lower.contains("secret")
                || key_lower.contains("password")
            {
                format!("{}=***", key)
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{}", base, redacted_query)
}

/// 向前端发送模型调试日志。Authorization/API Key 不进入 payload。
pub fn emit_llm_debug_log(
    app: &tauri::AppHandle,
    debug: &LlmDebugConfig,
    phase: &str,
    method: &str,
    url: &str,
    body: Option<&serde_json::Value>,
    status: Option<u16>,
    duration_ms: Option<u128>,
    detail: Option<serde_json::Value>,
) {
    if !debug.enabled {
        return;
    }

    let payload = serde_json::json!({
        "id": format!("llm-{}", uuid::Uuid::new_v4()),
        "timestamp": chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        "label": debug.label,
        "phase": phase,
        "method": method,
        "url": redact_url(url),
        "status": status,
        "duration_ms": duration_ms,
        "request_body": body,
        "detail": detail,
    });
    let _ = app.emit("llm-debug-log", payload);
}

/// 规范化 OpenAI-compatible 端点。
///
/// 支持用户填写 base URL、`/v1`、`/chat` 或完整 `/chat/completions`。
/// DeepSeek 官方 base URL 为 `https://api.deepseek.com`，其 `/models` 与
/// `/chat/completions` 都挂在根路径下，因此这里不会强行追加 `/v1`。
pub fn normalize_openai_compatible_endpoint(endpoint: &str) -> OpenAiCompatibleEndpoint {
    let raw = endpoint.trim().trim_end_matches('/').to_string();
    let base_url = if raw.ends_with("/chat/completions") {
        raw.trim_end_matches("/chat/completions").to_string()
    } else if raw.ends_with("/responses") {
        raw.trim_end_matches("/responses").to_string()
    } else if raw.ends_with("/chat") {
        raw.trim_end_matches("/chat").to_string()
    } else {
        raw
    };

    OpenAiCompatibleEndpoint {
        chat_url: format!("{}/chat/completions", base_url),
        responses_url: format!("{}/responses", base_url),
        models_url: format!("{}/models", base_url),
    }
}

/// 规范化端点 URL，确保以 `/chat/completions` 结尾
pub fn normalize_chat_url(endpoint: &str) -> String {
    normalize_openai_compatible_endpoint(endpoint).chat_url
}

/// Normalize an OpenAI base URL or full endpoint to the Responses API path.
pub fn normalize_responses_url(endpoint: &str) -> String {
    normalize_openai_compatible_endpoint(endpoint).responses_url
}

/// 构建 OpenAI-compatible 请求体，并按供应商能力决定是否附加 JSON 输出约束。
pub fn build_chat_completion_body(
    model: String,
    messages: serde_json::Value,
    temperature: f64,
    max_tokens: u32,
    stream: bool,
    response_format: Option<serde_json::Value>,
) -> serde_json::Value {
    let capabilities = LlmProviderCapabilities::detect("", &model);
    build_chat_completion_body_with_capabilities(
        model,
        messages,
        temperature,
        max_tokens,
        stream,
        response_format,
        capabilities,
    )
}

/// 使用调用方已推断出的 provider 能力构建请求体，避免自建兼容网关被模型名误判。
pub fn build_chat_completion_body_with_capabilities(
    model: String,
    messages: serde_json::Value,
    temperature: f64,
    max_tokens: u32,
    stream: bool,
    response_format: Option<serde_json::Value>,
    capabilities: LlmProviderCapabilities,
) -> serde_json::Value {
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": stream,
    });

    if stream {
        body["stream_options"] = serde_json::json!({
            "include_usage": true
        });
    }

    if capabilities.uses_max_completion_tokens {
        body["max_completion_tokens"] = serde_json::json!(max_tokens);
    } else {
        body["max_tokens"] = serde_json::json!(max_tokens);
    }

    if !capabilities.omit_temperature {
        body["temperature"] = serde_json::json!(temperature);
    }

    if let Some(format) = response_format {
        body["response_format"] = format;
    }

    body
}

/// Build a first-stage OpenAI Responses request for generic streaming flows.
///
/// Tool-calling writing agents still use Chat Completions because Responses
/// tool-call streaming has a different event model and requires its own state
/// machine.
pub fn build_responses_body(
    model: String,
    messages: serde_json::Value,
    max_tokens: u32,
    stream: bool,
) -> serde_json::Value {
    let mut instructions: Vec<String> = Vec::new();
    let mut input: Vec<serde_json::Value> = Vec::new();

    if let Some(items) = messages.as_array() {
        for item in items {
            let role = item
                .get("role")
                .and_then(|value| value.as_str())
                .unwrap_or("user")
                .trim()
                .to_ascii_lowercase();
            let content = item
                .get("content")
                .cloned()
                .unwrap_or_else(|| serde_json::json!(""));

            if role == "system" || role == "developer" {
                match content {
                    serde_json::Value::String(text) if !text.trim().is_empty() => {
                        instructions.push(text)
                    }
                    other if !other.is_null() => instructions.push(other.to_string()),
                    _ => {}
                }
                continue;
            }

            let response_role = if role == "assistant" {
                "assistant"
            } else {
                "user"
            };

            input.push(serde_json::json!({
                "role": response_role,
                "content": content,
            }));
        }
    }

    if input.is_empty() {
        input.push(serde_json::json!({
            "role": "user",
            "content": "",
        }));
    }

    let mut body = serde_json::json!({
        "model": model,
        "input": input,
        "stream": stream,
        "max_output_tokens": max_tokens,
    });

    if !instructions.is_empty() {
        body["instructions"] = serde_json::json!(instructions.join("\n\n"));
    }

    body
}

/// 根据用户设置为 reqwest 客户端附加代理配置。
///
/// reqwest 支持 `http://`、`https://`、`socks5://` 等 URL；这里保留原始错误，
/// 便于前端提示代理格式或连接问题。
fn apply_proxy(
    builder: reqwest::ClientBuilder,
    proxy_config: &LlmProxyConfig,
) -> Result<reqwest::ClientBuilder, String> {
    if !proxy_config.enabled {
        return Ok(builder);
    }

    let proxy_url = proxy_config
        .url
        .as_deref()
        .ok_or_else(|| "已启用代理，但代理地址为空".to_string())?;

    let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| format!("代理配置无效: {}", e))?;
    Ok(builder.proxy(proxy))
}

/// 创建可配置代理的 HTTP 客户端。
pub fn build_http_client(
    timeout: Option<std::time::Duration>,
    proxy_config: &LlmProxyConfig,
) -> Result<reqwest::Client, String> {
    let mut builder =
        reqwest::Client::builder().connect_timeout(std::time::Duration::from_secs(30));

    if let Some(timeout) = timeout {
        builder = builder.timeout(timeout);
    }

    let builder = apply_proxy(builder, proxy_config)?;
    builder
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {}", e))
}

/// 创建流式请求 HTTP 客户端（无全局超时，仅靠连接超时保护）
pub fn build_streaming_client(proxy_config: &LlmProxyConfig) -> Result<reqwest::Client, String> {
    build_http_client(None, proxy_config)
}

fn value_to_u64(value: &serde_json::Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| value.as_f64().map(|n| n.max(0.0) as u64))
        .or_else(|| value.as_str().and_then(|s| s.parse::<u64>().ok()))
}

fn nested_u64(value: &serde_json::Value, path: &[&str]) -> Option<u64> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    value_to_u64(current)
}

fn first_u64(value: &serde_json::Value, paths: &[&[&str]]) -> Option<u64> {
    paths.iter().find_map(|path| nested_u64(value, path))
}

/// 从 OpenAI-compatible 响应中提取 usage；兼容 OpenAI、DeepSeek 以及常见网关的字段别名。
pub fn parse_token_usage_from_response(
    response_json: &serde_json::Value,
    api_url: &str,
    fallback_model: &str,
    label: &str,
) -> Option<LlmTokenUsage> {
    let usage = response_json.get("usage")?;
    if usage.is_null() {
        return None;
    }

    let prompt_tokens =
        first_u64(usage, &[&["prompt_tokens"][..], &["input_tokens"][..]]).unwrap_or(0);
    let completion_tokens =
        first_u64(usage, &[&["completion_tokens"][..], &["output_tokens"][..]]).unwrap_or(0);
    let total_tokens = first_u64(usage, &[&["total_tokens"][..]])
        .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens));
    let cache_read_tokens = first_u64(
        usage,
        &[
            &["prompt_tokens_details", "cached_tokens"][..],
            &["input_tokens_details", "cached_tokens"][..],
            &["input_token_details", "cached_tokens"][..],
            &["cache_read_input_tokens"][..],
            &["prompt_cache_read_tokens"][..],
            &["prompt_cache_hit_tokens"][..],
            &["cache_hit_tokens"][..],
            &["cached_tokens"][..],
        ],
    )
    .unwrap_or(0);
    let explicit_cache_write_tokens = first_u64(
        usage,
        &[
            &["cache_creation_input_tokens"][..],
            &["prompt_cache_creation_tokens"][..],
            &["prompt_cache_write_tokens"][..],
            &["cache_write_tokens"][..],
        ],
    );
    let cache_miss_tokens = first_u64(
        usage,
        &[
            &["prompt_cache_miss_tokens"][..],
            &["cache_miss_tokens"][..],
            &["uncached_tokens"][..],
        ],
    )
    .unwrap_or_else(|| prompt_tokens.saturating_sub(cache_read_tokens));
    // OpenAI/DeepSeek 不都返回显式写入量；没有写入字段时用未命中输入量作为保守估算。
    let cache_write_tokens = explicit_cache_write_tokens.unwrap_or(cache_miss_tokens);
    let reasoning_tokens = first_u64(
        usage,
        &[
            &["completion_tokens_details", "reasoning_tokens"][..],
            &["output_tokens_details", "reasoning_tokens"][..],
            &["reasoning_tokens"][..],
        ],
    )
    .unwrap_or(0);

    if prompt_tokens == 0
        && completion_tokens == 0
        && total_tokens == 0
        && cache_read_tokens == 0
        && cache_miss_tokens == 0
    {
        return None;
    }

    let model = response_json
        .get("model")
        .and_then(|m| m.as_str())
        .filter(|m| !m.trim().is_empty())
        .unwrap_or(fallback_model)
        .to_string();
    let provider = LlmProviderCapabilities::detect(api_url, &model)
        .flavor
        .as_str()
        .to_string();

    Some(LlmTokenUsage {
        provider,
        model,
        label: label.to_string(),
        prompt_tokens,
        completion_tokens,
        total_tokens,
        cache_read_tokens,
        cached_tokens: cache_read_tokens,
        cache_write_tokens,
        cache_miss_tokens,
        reasoning_tokens,
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    })
}

fn has_stream_usage_request(body: &serde_json::Value) -> bool {
    body.get("stream_options")
        .and_then(|options| options.get("include_usage"))
        .and_then(|enabled| enabled.as_bool())
        .unwrap_or(false)
}

fn remove_stream_usage_request(body: &mut serde_json::Value) {
    if let Some(map) = body.as_object_mut() {
        map.remove("stream_options");
    }
}

fn is_stream_usage_compat_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let names_stream_usage = lower.contains("stream_options") || lower.contains("include_usage");
    names_stream_usage
        && (lower.contains("unknown")
            || lower.contains("unsupported")
            || lower.contains("unrecognized")
            || lower.contains("not support")
            || lower.contains("not supported")
            || lower.contains("invalid")
            || lower.contains("extra")
            || lower.contains("forbidden"))
}

/// 控制流式解析时是否把模型输出转发给前端。
#[derive(Clone)]
pub struct StreamEmitOptions {
    pub emit_content: bool,
    pub emit_reasoning: bool,
    pub debug: LlmDebugConfig,
    pub run_emitter: Option<AgentRunEmitter>,
    pub cancellation: Option<AgentCancellation>,
    /// Optional correlation ID for legacy chat-stream consumers. When set,
    /// content events carry `{ request_id, payload }` so concurrent outline
    /// jobs cannot consume each other's tokens.
    pub request_id: Option<String>,
}

impl Default for StreamEmitOptions {
    fn default() -> Self {
        Self {
            emit_content: true,
            emit_reasoning: true,
            debug: LlmDebugConfig::disabled(),
            run_emitter: None,
            cancellation: None,
            request_id: None,
        }
    }
}

fn emit_stream_event(
    app: Option<&tauri::AppHandle>,
    emit_options: &StreamEmitOptions,
    event_type: &str,
    legacy_event_name: &str,
    payload: String,
) {
    if let Some(emitter) = &emit_options.run_emitter {
        let _ = emitter.emit(event_type, serde_json::json!(payload));
    } else if let Some(app) = app {
        if let Some(request_id) = &emit_options.request_id {
            let _ = app.emit(
                legacy_event_name,
                serde_json::json!({ "request_id": request_id, "payload": payload }),
            );
        } else {
            let _ = app.emit(legacy_event_name, payload);
        }
    }
}

/// 发送流式请求并解析 SSE 响应；工具规划阶段可关闭正文 token 转发，避免污染编辑器。
pub async fn send_streaming_request_with_options(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
    emit_options: StreamEmitOptions,
) -> Result<StreamRoundResult, String> {
    send_agent_stream(Some(app), client, api_url, api_key, body, emit_options).await
}

/// The headless evaluation runner uses the same parser and cancellation
/// path as the editor. It never forwards request metadata or response bodies
/// to diagnostics. Errors crossing that boundary carry only stable categories.
pub async fn send_agent_stream(
    app: Option<&tauri::AppHandle>,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
    emit_options: StreamEmitOptions,
) -> Result<StreamRoundResult, String> {
    let mut effective_body = body.clone();
    let mut retried_without_usage = false;

    loop {
        match send_streaming_request_once(
            app,
            client,
            api_url,
            api_key,
            &effective_body,
            emit_options.clone(),
        )
        .await
        {
            Ok(result) => return Ok(result),
            Err(err)
                if !retried_without_usage
                    && has_stream_usage_request(&effective_body)
                    && is_stream_usage_compat_error(&err) =>
            {
                retried_without_usage = true;
                remove_stream_usage_request(&mut effective_body);
                if let Some(app) = app {
                    emit_llm_debug_log(
                        app,
                        &emit_options.debug,
                        "compat_fallback",
                        "POST",
                        api_url,
                        Some(&effective_body),
                        None,
                        None,
                        Some(serde_json::json!({
                            "reason": "stream_options.include_usage is not accepted by this endpoint; retried without usage telemetry",
                            "original_error": err,
                        })),
                    );
                }
                continue;
            }
            Err(err) => return Err(err),
        }
    }
}

async fn send_streaming_request_once(
    app: Option<&tauri::AppHandle>,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
    emit_options: StreamEmitOptions,
) -> Result<StreamRoundResult, String> {
    let started_at = Instant::now();
    if let Some(app) = app {
        emit_llm_debug_log(
            app,
            &emit_options.debug,
            "request",
            "POST",
            api_url,
            Some(body),
            None,
            None,
            None,
        );
    }

    let response_future = client
        .post(api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(body)
        .send();
    let response_result = if let Some(cancellation) = &emit_options.cancellation {
        tokio::select! {
            result = response_future => result,
            _ = cancellation.cancelled() => return Err("生成已取消".to_string()),
        }
    } else {
        response_future.await
    };
    let response = response_result.map_err(|e| {
        if app.is_none() {
            return if e.is_timeout() {
                "请求超时"
            } else if e.is_connect() {
                "无法连接模型服务"
            } else {
                "请求失败"
            }
            .to_owned();
        }
        let msg = format!("请求失败: {}", e);
        if let Some(app) = app {
            emit_llm_debug_log(
                app,
                &emit_options.debug,
                "error",
                "POST",
                api_url,
                Some(body),
                None,
                Some(started_at.elapsed().as_millis()),
                Some(serde_json::json!({ "error": msg })),
            );
        }
        if let Some(app) = app {
            emit_llm_error(app, &msg);
        }
        msg
    })?;

    if let Some(app) = app {
        emit_llm_debug_log(
            app,
            &emit_options.debug,
            "response",
            "POST",
            api_url,
            Some(body),
            Some(response.status().as_u16()),
            Some(started_at.elapsed().as_millis()),
            None,
        );
    }

    if !response.status().is_success() {
        let status = response.status();
        let read = tokio::time::timeout(std::time::Duration::from_secs(30), response.text());
        let body_text = if let Some(cancel) = &emit_options.cancellation {
            tokio::select! {
                _ = cancel.cancelled() => return Err("生成已取消".to_owned()),
                result = read => result,
            }
        } else {
            read.await
        }
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
        if app.is_none() {
            let detail =
                if has_stream_usage_request(body) && is_stream_usage_compat_error(&body_text) {
                    " unsupported stream_options"
                } else {
                    ""
                };
            return Err(format!("API 错误 HTTP {}{detail}", status.as_u16()));
        }
        let err = format!("API 错误 HTTP {}: {}", status, body_text);

        if let Some(app) = app {
            emit_llm_debug_log(
                app,
                &emit_options.debug,
                "error",
                "POST",
                api_url,
                Some(body),
                Some(status.as_u16()),
                Some(started_at.elapsed().as_millis()),
                Some(serde_json::json!({ "error": err, "response_body": body_text })),
            );
        }
        if !(has_stream_usage_request(body) && is_stream_usage_compat_error(&body_text)) {
            if let Some(app) = app {
                emit_llm_error(app, &body_text);
            }
        }
        return Err(err);
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut decoder = StreamingUtf8Decoder::new();
    let mut tool_calls_map: HashMap<usize, ToolCallTracker> = HashMap::new();
    let mut content = String::new();
    let mut reasoning_content = String::new();
    let mut finish_reason: Option<String> = None;
    let request_model = body
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or("")
        .to_string();
    let mut token_usage: Option<LlmTokenUsage> = None;

    let mut consume = |json: &serde_json::Value| -> Result<(), String> {
        if !json["error"].is_null() {
            return Err("模型服务返回错误事件".to_owned());
        }
        if let Some(usage) = parse_token_usage_from_response(
            json,
            api_url,
            &request_model,
            &emit_options.debug.label,
        ) {
            token_usage = Some(usage);
        }
        if let Some(reason) = json
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("finish_reason"))
            .and_then(|r| r.as_str())
        {
            finish_reason = Some(reason.to_string());
        }
        if let Some(delta) = json
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("delta").or_else(|| c.get("message")))
        {
            if let Some(r) = delta.get("reasoning_content").and_then(|r| r.as_str()) {
                reasoning_content.push_str(r);
                // 思维链 token 单独事件，不混入 chat-token 以免污染 <story> 标签检测
                if emit_options.emit_reasoning {
                    emit_stream_event(
                        app,
                        &emit_options,
                        "reasoning",
                        "chat-reasoning",
                        r.to_string(),
                    );
                }
            }
            if let Some(c) = delta.get("content").and_then(|c| c.as_str()) {
                content.push_str(c);
                if emit_options.emit_content {
                    emit_stream_event(app, &emit_options, "token", "chat-token", c.to_string());
                }
            }
            if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                for (offset, tc) in tcs.iter().enumerate() {
                    let index = tc
                        .get("index")
                        .and_then(|i| i.as_u64())
                        .unwrap_or(offset as u64) as usize;
                    let entry = tool_calls_map
                        .entry(index)
                        .or_insert_with(ToolCallTracker::default);
                    if let Some(id) = tc.get("id").and_then(|i| i.as_str()) {
                        if entry.id.is_empty() {
                            entry.id = id.to_string();
                        }
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = func.get("name").and_then(|n| n.as_str()) {
                            if entry.name.is_empty() {
                                entry.name = name.to_string();
                            }
                        }
                        if let Some(args) = func.get("arguments").and_then(|a| a.as_str()) {
                            entry.arguments.push_str(args);
                        }
                    }
                }
            }
        }
        Ok(())
    };

    let read_timeout = std::time::Duration::from_secs(120); // 单个 chunk 读取超时
    let mut is_done = false;
    loop {
        if is_done {
            break;
        }
        let chunk_future = tokio::time::timeout(read_timeout, stream.next());
        let chunk_result = if let Some(cancellation) = &emit_options.cancellation {
            tokio::select! {
                result = chunk_future => result,
                _ = cancellation.cancelled() => return Err("生成已取消".to_string()),
            }
        } else {
            chunk_future.await
        };
        let chunk_result = match chunk_result {
            Ok(Some(result)) => result,
            Ok(None) => {
                // Some relays omit the final line break on their last SSE frame.
                if !buffer.trim().is_empty() {
                    let data = buffer.trim().trim_start_matches("data:").trim();
                    if data != "[DONE]" {
                        let json = serde_json::from_str::<serde_json::Value>(data)
                            .map_err(|_| "模型响应不是有效的 JSON 或 SSE".to_owned())?;
                        consume(&json)?;
                    }
                }
                break;
            }
            Err(_) => {
                // 超时：超过 120 秒未收到任何数据
                return Err("STALL: 服务端超过120秒无响应数据".to_string());
            }
        };
        match chunk_result {
            Ok(chunk) => {
                let text = decoder
                    .push(&chunk)
                    .map_err(|_| "模型响应包含无效 UTF-8".to_owned())?;
                buffer.push_str(&text);

                // Gateways may return one JSON object even for stream=true.
                // Preserve pretty-printed JSON across chunks, including newlines.
                if buffer.trim_start().starts_with('{') {
                    continue;
                }
                while let Some(pos) = buffer.find('\n') {
                    let line = buffer[..pos].trim();
                    if let Some(data) = line.strip_prefix("data:").map(str::trim) {
                        if data == "[DONE]" {
                            is_done = true;
                            break;
                        }
                        if !data.is_empty() {
                            let json = serde_json::from_str::<serde_json::Value>(data)
                                .map_err(|_| "模型响应包含无效 SSE 数据".to_owned())?;
                            consume(&json)?;
                        }
                    }
                    buffer.drain(..=pos);
                }
            }
            Err(e) => {
                if app.is_none() {
                    return Err("模型响应流中断".to_owned());
                }
                return Err(format!("流中断: {}", e));
            }
        }
    }

    // 将 tool_calls_map 按索引排序转为 Vec
    decoder
        .finish()
        .map_err(|_| "模型响应包含无效 UTF-8".to_owned())?;

    if app.is_none()
        && content.trim().is_empty()
        && tool_calls_map.is_empty()
        && finish_reason.is_none()
    {
        return Err("模型响应没有可用正文或工具调用".to_owned());
    }
    let mut keys: Vec<usize> = tool_calls_map.keys().cloned().collect();
    keys.sort();
    let tool_calls: Vec<ToolCallTracker> = keys
        .into_iter()
        .map(|k| {
            let mut call = tool_calls_map.remove(&k).unwrap();
            if call.id.is_empty() {
                call.id = format!("call_{}", k);
            }
            call
        })
        .collect();

    if let Some(app) = app {
        emit_llm_debug_log(
            app,
            &emit_options.debug,
            "stream_complete",
            "POST",
            api_url,
            Some(body),
            Some(200),
            Some(started_at.elapsed().as_millis()),
            Some(serde_json::json!({
                "content_chars": content.chars().count(),
                "reasoning_chars": reasoning_content.chars().count(),
                "finish_reason": finish_reason,
                "token_usage": token_usage.as_ref(),
                "tool_calls": tool_calls.iter().map(|call| {
                    serde_json::json!({
                        "id": call.id,
                        "name": call.name,
                        "arguments_chars": call.arguments.chars().count(),
                    })
                }).collect::<Vec<_>>()
            })),
        );
    }

    Ok(StreamRoundResult {
        content,
        reasoning_content,
        tool_calls,
        usage: token_usage,
    })
}

/// 构建包含 tool_calls 数组的 assistant 消息 JSON
fn response_event_type(event_name: Option<&str>, json: &serde_json::Value) -> String {
    event_name
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().to_string())
        .or_else(|| {
            json.get("type")
                .and_then(|value| value.as_str())
                .map(|value| value.to_string())
        })
        .unwrap_or_default()
}

pub fn extract_responses_text_delta(
    event_name: Option<&str>,
    json: &serde_json::Value,
) -> Option<String> {
    let event_type = response_event_type(event_name, json);
    if event_type == "response.output_text.delta" {
        return json
            .get("delta")
            .and_then(|value| value.as_str())
            .map(|value| value.to_string());
    }

    if event_type == "response.output_text.done" {
        return json
            .get("text")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .map(|value| value.to_string());
    }

    None
}

pub fn parse_token_usage_from_responses_event(
    event_json: &serde_json::Value,
    api_url: &str,
    fallback_model: &str,
    label: &str,
) -> Option<LlmTokenUsage> {
    parse_token_usage_from_response(event_json, api_url, fallback_model, label).or_else(|| {
        event_json.get("response").and_then(|response| {
            parse_token_usage_from_response(response, api_url, fallback_model, label)
        })
    })
}

fn responses_event_error_message(event_type: &str, json: &serde_json::Value) -> Option<String> {
    if !(event_type == "error"
        || event_type == "response.failed"
        || event_type == "response.incomplete")
    {
        return None;
    }

    let direct_message = json
        .get("error")
        .and_then(|error| error.get("message").or(Some(error)))
        .and_then(|value| value.as_str())
        .map(|value| value.to_string());
    if direct_message.is_some() {
        return direct_message;
    }

    json.get("response")
        .and_then(|response| {
            response
                .get("error")
                .and_then(|error| error.get("message").or(Some(error)))
                .and_then(|value| value.as_str())
                .map(|value| value.to_string())
                .or_else(|| {
                    response
                        .get("incomplete_details")
                        .and_then(|details| details.get("reason"))
                        .and_then(|value| value.as_str())
                        .map(|value| value.to_string())
                })
        })
        .or_else(|| Some(json.to_string()))
}

/// Stream an OpenAI official Responses API request and translate text events
/// into the existing frontend chat-token/chat-done event channel.
pub async fn send_responses_streaming_request_with_options(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
    emit_options: StreamEmitOptions,
) -> Result<StreamRoundResult, String> {
    eprintln!(
        "[llm_shared] send_responses_streaming_request -> POST {}",
        api_url
    );
    let started_at = Instant::now();
    emit_llm_debug_log(
        app,
        &emit_options.debug,
        "request",
        "POST",
        api_url,
        Some(body),
        None,
        None,
        None,
    );

    let response_future = client
        .post(api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(body)
        .send();
    let response_result = if let Some(cancellation) = &emit_options.cancellation {
        tokio::select! {
            result = response_future => result,
            _ = cancellation.cancelled() => return Err("生成已取消".to_string()),
        }
    } else {
        response_future.await
    };
    let response = response_result.map_err(|e| {
        let msg = format!("请求失败: {}", e);
        emit_llm_debug_log(
            app,
            &emit_options.debug,
            "error",
            "POST",
            api_url,
            Some(body),
            None,
            Some(started_at.elapsed().as_millis()),
            Some(serde_json::json!({ "error": msg })),
        );
        emit_llm_error(app, &msg);
        msg
    })?;

    let status = response.status();
    emit_llm_debug_log(
        app,
        &emit_options.debug,
        "response",
        "POST",
        api_url,
        Some(body),
        Some(status.as_u16()),
        Some(started_at.elapsed().as_millis()),
        None,
    );

    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        let err = format!("API 错误 HTTP {}: {}", status, body_text);
        emit_llm_debug_log(
            app,
            &emit_options.debug,
            "error",
            "POST",
            api_url,
            Some(body),
            Some(status.as_u16()),
            Some(started_at.elapsed().as_millis()),
            Some(serde_json::json!({ "error": err, "response_body": body_text })),
        );
        emit_llm_error(app, &body_text);
        return Err(err);
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut decoder = StreamingUtf8Decoder::new();
    let mut content = String::new();
    let mut finish_reason: Option<String> = None;
    let mut terminal_error: Option<String> = None;
    let request_model = body
        .get("model")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string();
    let mut token_usage: Option<LlmTokenUsage> = None;
    let mut current_event: Option<String> = None;
    let read_timeout = std::time::Duration::from_secs(120);
    let mut is_done = false;

    while !is_done {
        let chunk_future = tokio::time::timeout(read_timeout, stream.next());
        let chunk_result = if let Some(cancellation) = &emit_options.cancellation {
            tokio::select! {
                result = chunk_future => result,
                _ = cancellation.cancelled() => return Err("生成已取消".to_string()),
            }
        } else {
            chunk_future.await
        };
        let chunk_result = match chunk_result {
            Ok(Some(result)) => result,
            Ok(None) => break,
            Err(_) => {
                if !content.is_empty() {
                    break;
                }
                return Err("STALL: 服务端超过 120 秒无响应数据".to_string());
            }
        };

        let chunk = chunk_result.map_err(|e| format!("流中断: {}", e))?;
        let text = decoder
            .push(&chunk)
            .map_err(|e| format!("stream UTF-8 decode failed: {}", e))?;
        buffer.push_str(&text);

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim().to_string();
            buffer = buffer[pos + 1..].to_string();

            if line.is_empty() || line.starts_with(':') {
                continue;
            }

            if let Some(event) = line.strip_prefix("event:") {
                current_event = Some(event.trim().to_string());
                continue;
            }

            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                is_done = true;
                break;
            }

            let Ok(json) = serde_json::from_str::<serde_json::Value>(data) else {
                current_event = None;
                continue;
            };
            let event_type = response_event_type(current_event.as_deref(), &json);

            if let Some(usage) = parse_token_usage_from_responses_event(
                &json,
                api_url,
                &request_model,
                &emit_options.debug.label,
            ) {
                token_usage = Some(usage);
            }

            if let Some(err) = responses_event_error_message(&event_type, &json) {
                terminal_error = Some(err);
                is_done = true;
                break;
            }

            if let Some(delta) = extract_responses_text_delta(current_event.as_deref(), &json) {
                if event_type == "response.output_text.done" && !content.is_empty() {
                    current_event = None;
                    continue;
                }
                content.push_str(&delta);
                if emit_options.emit_content {
                    emit_stream_event(Some(app), &emit_options, "token", "chat-token", delta);
                }
            }

            if event_type == "response.completed" || event_type == "response.done" {
                finish_reason = Some("completed".to_string());
                is_done = true;
                break;
            }

            current_event = None;
        }
    }

    decoder
        .finish()
        .map_err(|e| format!("stream UTF-8 decode failed: {}", e))?;

    emit_llm_debug_log(
        app,
        &emit_options.debug,
        "stream_complete",
        "POST",
        api_url,
        Some(body),
        Some(200),
        Some(started_at.elapsed().as_millis()),
        Some(serde_json::json!({
            "protocol": "responses",
            "content_chars": content.chars().count(),
            "finish_reason": finish_reason,
            "token_usage": token_usage.as_ref(),
            "terminal_error": terminal_error,
        })),
    );

    if content.is_empty() {
        if let Some(err) = terminal_error {
            emit_llm_error(app, &err);
            return Err(err);
        }
    }

    Ok(StreamRoundResult {
        content,
        reasoning_content: String::new(),
        tool_calls: Vec::new(),
        usage: token_usage,
    })
}

pub fn build_assistant_tool_message(
    content: &str,
    reasoning_content: &str,
    tool_calls: &[ToolCallTracker],
    preserve_reasoning_content: bool,
) -> serde_json::Value {
    let mapped: Vec<serde_json::Value> = tool_calls
        .iter()
        .map(|t| {
            serde_json::json!({
                "id": t.id,
                "type": "function",
                "function": {
                    "name": t.name,
                    "arguments": t.arguments
                }
            })
        })
        .collect();

    let mut message = serde_json::json!({
        "role": "assistant",
        "content": if content.is_empty() { serde_json::json!("") } else { serde_json::json!(content) },
        "tool_calls": mapped
    });

    if preserve_reasoning_content && !reasoning_content.is_empty() {
        message["reasoning_content"] = serde_json::json!(reasoning_content);
    }

    message
}

/// 构建标准 tool 响应消息；严格兼容端只需要 tool_call_id 与 content。
pub fn build_tool_result_message(tool_call_id: &str, content: String) -> serde_json::Value {
    serde_json::json!({
        "role": "tool",
        "tool_call_id": tool_call_id,
        "content": content
    })
}

/// 构建对象参数 schema。strict 模式下补齐 `additionalProperties: false`。
pub fn object_schema(
    properties: serde_json::Value,
    required: Vec<&str>,
    strict: bool,
) -> serde_json::Value {
    let mut schema = serde_json::json!({
        "type": "object",
        "properties": properties,
        "required": required,
    });
    if strict {
        schema["additionalProperties"] = serde_json::json!(false);
    }
    schema
}

/// 构建 OpenAI Chat Completions function tool；strict 仅在明确支持的 provider 上启用。
pub fn build_function_tool(
    name: &str,
    description: &str,
    parameters: serde_json::Value,
    strict: bool,
) -> serde_json::Value {
    let mut function = serde_json::json!({
        "name": name,
        "description": description,
        "parameters": parameters,
    });
    if strict {
        function["strict"] = serde_json::json!(true);
    }
    serde_json::json!({
        "type": "function",
        "function": function,
    })
}

fn optional_string(description: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "string",
        "description": description,
    })
}

fn optional_integer(description: &str) -> serde_json::Value {
    serde_json::json!({
        "type": "integer",
        "description": description,
    })
}

fn no_args_schema(strict: bool) -> serde_json::Value {
    object_schema(serde_json::json!({}), vec![], strict)
}

fn required_fields(
    strict: bool,
    base: Vec<&'static str>,
    optionals: Vec<&'static str>,
) -> Vec<&'static str> {
    if strict {
        base.into_iter().chain(optionals).collect()
    } else {
        base
    }
}

/// 从完整工具列表中筛选当前阶段允许使用的工具，避免模型一次面对过多选择。
pub fn filter_tools_by_names(tools: &serde_json::Value, names: &[&str]) -> serde_json::Value {
    let filtered = tools
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|tool| {
                    tool.get("function")
                        .and_then(|f| f.get("name"))
                        .and_then(|n| n.as_str())
                        .map(|name| names.contains(&name))
                        .unwrap_or(false)
                })
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    serde_json::json!(filtered)
}

/// 将工具和 provider 兼容参数附加到请求体。
pub fn attach_tools_to_body(
    body: &mut serde_json::Value,
    tools: serde_json::Value,
    capabilities: LlmProviderCapabilities,
    required_tool: Option<&str>,
) {
    body["tools"] = tools;
    if !capabilities.supports_tool_choice {
        return;
    }

    body["tool_choice"] = if let Some(tool_name) = required_tool {
        if capabilities.supports_named_tool_choice {
            serde_json::json!({
                "type": "function",
                "function": { "name": tool_name }
            })
        } else {
            serde_json::json!("auto")
        }
    } else {
        serde_json::json!("auto")
    };

    if capabilities.supports_parallel_tool_calls {
        // 写作工具大多有顺序依赖，禁用并行能避免“先读正文还是先读章节列表”的竞态。
        body["parallel_tool_calls"] = serde_json::json!(false);
    }
}

fn read_non_empty_string(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 构建写作/灵感 Agent 的标准工具定义；写作 Agent 可额外包含确定性上下文包工具。
pub fn build_standard_tools(
    think_desc: &str,
    strict: bool,
    include_context_pack: bool,
) -> serde_json::Value {
    let mut tools = vec![
        build_function_tool(
            "search_knowledge",
            "搜索或者查阅项目知识库中的设定（如人物、势力、世界观等）。如果不确定某个专有名词的意思或关联人物关系，请主动使用此工具检索。",
            object_schema(
                serde_json::json!({
                    "query": { "type": "string", "description": "模糊搜索关键词（如角色名、势力名等）" },
                    "category": optional_string("限定分类：character, faction, location, item, system_rule, worldview_element, historical_event, relationship 等；不限定时传空字符串"),
                }),
                required_fields(strict, vec!["query"], vec!["category"]),
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "search_novel_text",
            "在本项目已写章节中按内容相关性检索情节、人物行为和设定线索。需要回忆非相邻章节的具体事件、证据或伏笔时必须先检索，再根据返回的卷、文件、行号和原文片段写作。检索无结果时不要虚构前文事实。",
            object_schema(
                serde_json::json!({
                    "query": { "type": "string", "description": "具体检索问题或短语，优先包含人物名、关键事件和需要核实的事实" },
                    "limit": optional_integer("返回结果数，建议 3-8，最大 12"),
                }),
                required_fields(strict, vec!["query"], vec!["limit"]),
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_outline",
            "获取当前项目的整体卷章大纲（非正文，仅大纲和简介），用于掌握全局情节走向。",
            no_args_schema(strict),
            strict,
        ),
        build_function_tool(
            "list_chapters",
            "列出所有已写的章节文件名与卷名路径，用于在使用 read_chapter 时获取正确参数。",
            no_args_schema(strict),
            strict,
        ),
        build_function_tool(
            "read_chapter",
            "读取某个已写章节的正文内容，用于回顾前文细节以保持剧情连贯。",
            object_schema(
                serde_json::json!({
                    "volume": { "type": "string", "description": "卷文件夹名（如 Volume_1_卷名）" },
                    "filename": { "type": "string", "description": "章节文件名（含 .md 后缀）" },
                }),
                vec!["volume", "filename"],
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "list_arc_summaries",
            "列出所有已生成的层级摘要。优先使用摘要掌握远期剧情，避免逐章塞满上下文。",
            no_args_schema(strict),
            strict,
        ),
        build_function_tool(
            "read_arc_summary",
            "读取某份层级摘要的完整内容，包含核心剧情、人物动态和伏笔线索。",
            object_schema(
                serde_json::json!({
                    "summary_id": { "type": "string", "description": "摘要 ID（从 list_arc_summaries 获取）" },
                }),
                vec!["summary_id"],
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "think_out_loud",
            think_desc,
            object_schema(
                serde_json::json!({
                    "thought": { "type": "string", "description": "内部思考内容、查阅计划或写前提纲" },
                }),
                vec!["thought"],
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_character_profile",
            "获取某个角色的完整人物档案，包括外貌、性格、说话风格、弧光、能力和背景。",
            object_schema(
                serde_json::json!({
                    "name": { "type": "string", "description": "角色名称（精确匹配）" },
                }),
                vec!["name"],
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_character_state",
            "获取某个角色在指定章节（或最新）的状态快照，包括情绪、位置、目标等。",
            object_schema(
                serde_json::json!({
                    "name": { "type": "string", "description": "角色名称" },
                    "chapter": optional_string("章节引用；不指定时传空字符串，返回最新状态"),
                }),
                required_fields(strict, vec!["name"], vec!["chapter"]),
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_character_relationships",
            "获取某个角色的所有人物关系列表，包括关系类型、关系动态和演变历程。",
            object_schema(
                serde_json::json!({
                    "name": { "type": "string", "description": "角色名称" },
                }),
                vec!["name"],
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_active_plot_threads",
            "获取当前所有活跃伏笔/剧情线，帮助写作时推进或呼应已有伏笔。",
            object_schema(
                serde_json::json!({
                    "status_filter": optional_string("可选状态过滤：planted/hinted/active/partially_resolved/resolved/abandoned；不限定时传空字符串"),
                }),
                required_fields(strict, vec![], vec!["status_filter"]),
                strict,
            ),
            strict,
        ),
        build_function_tool(
            "get_timeline",
            "获取故事时间线上的事件记录，用于确保时间和地点连续性。",
            object_schema(
                serde_json::json!({
                    "timeline_name": optional_string("时间线名称；默认主线时间轴时传空字符串"),
                    "last_n": optional_integer("只返回最近 N 个事件；不限制时传 0"),
                }),
                required_fields(strict, vec![], vec!["timeline_name", "last_n"]),
                strict,
            ),
            strict,
        ),
    ];

    if include_context_pack {
        tools.insert(
            0,
            build_function_tool(
                "prepare_chapter_context",
                "一次性准备当前章节写作上下文包：大纲定位、上一章末尾、层级摘要、角色档案、状态、关系、活跃伏笔和时间线。写小说前优先调用此工具。",
                object_schema(
                    serde_json::json!({
                        "volume_title": optional_string("当前卷标题；未知时传空字符串，后端会使用当前章节默认值"),
                        "volume_folder": optional_string("当前卷目录名；未知时传空字符串，后端会自动匹配"),
                        "chapter_title": optional_string("当前章节标题；未知时传空字符串，后端会使用当前章节默认值"),
                        "chapter_id": optional_string("当前章节在大纲中的 ID；未知时传空字符串"),
                        "chapter_filename": optional_string("当前章节文件名；未知时传空字符串"),
                        "chapter_index": optional_integer("当前章节在卷内的序号；未知时传 0"),
                        "involved_characters": {
                            "type": "array",
                            "description": "本章涉及人物名称列表；没有时传空数组",
                            "items": { "type": "string" }
                        },
                        "max_previous_chapters": { "type": "integer", "description": "读取前文章数；普通模式建议 1-3，长上下文模式可用 8-80，最终由后端预算器决定完整正文或尾段" },
                        "include_summaries": { "type": "boolean", "description": "是否包含层级摘要" },
                        "long_context": { "type": "boolean", "description": "是否启用长上下文包；未知时传 false，后端会合并当前设置" },
                        "max_output_tokens": optional_integer("当前模型输出 token 上限；未知时传 0，后端会使用设置中的默认值"),
                    }),
                    if strict {
                        vec![
                            "volume_title",
                            "volume_folder",
                            "chapter_title",
                            "chapter_id",
                            "chapter_filename",
                            "chapter_index",
                            "involved_characters",
                            "max_previous_chapters",
                            "include_summaries",
                            "long_context",
                            "max_output_tokens",
                        ]
                    } else {
                        vec![]
                    },
                    strict,
                ),
                strict,
            ),
        );
    }

    serde_json::json!(tools)
}

/// 按工具名称执行调用，派发到对应的处理函数
pub async fn execute_tool(name: &str, args: &serde_json::Value, project_path: &str) -> String {
    match name {
        "prepare_chapter_context" => {
            let request = ChapterContextRequest::from_tool_args(args);
            prepare_chapter_context(project_path, request).await
        }
        "search_knowledge" => {
            let query = args
                .get("query")
                .and_then(|q| q.as_str())
                .unwrap_or("")
                .to_string();
            let category = read_non_empty_string(args, "category");
            match search_knowledge(project_path.to_string(), query, category).await {
                Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                Err(e) => format!("Error: {}", e),
            }
        }
        "search_novel_text" => {
            let query = args
                .get("query")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let limit = args
                .get("limit")
                .and_then(|value| value.as_u64())
                .map(|value| value as usize);
            match search_novel_text(project_path.to_string(), query.to_string(), limit).await {
                Ok(results) => {
                    serde_json::to_string_pretty(&results).unwrap_or_else(|_| "[]".to_string())
                }
                Err(error) => format!("Error: {error}"),
            }
        }
        "get_outline" => match load_outline(project_path.to_string()).await {
            Ok(res) => serde_json::to_string(&res.data).unwrap_or_else(|_| "[]".to_string()),
            Err(e) => format!("Error: {}", e),
        },
        "list_chapters" => match list_chapters(project_path.to_string()).await {
            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
            Err(e) => format!("Error: {}", e),
        },
        "read_chapter" => {
            let volume = args
                .get("volume")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let filename = args
                .get("filename")
                .and_then(|f| f.as_str())
                .unwrap_or("")
                .to_string();
            match read_chapter(project_path.to_string(), volume, filename).await {
                Ok(res) => res.data.unwrap_or_default(),
                Err(e) => format!("Error: {}", e),
            }
        }
        "list_arc_summaries" => match list_summaries(project_path.to_string()).await {
            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
            Err(e) => format!("Error: {}", e),
        },
        "read_arc_summary" => {
            let sid = args
                .get("summary_id")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            match read_summary(project_path.to_string(), sid).await {
                Ok(res) => res.data.unwrap_or_default(),
                Err(e) => format!("Error: {}", e),
            }
        }
        "think_out_loud" => {
            "Ack. Thought recorded. Please proceed with next tool or finish.".to_string()
        }
        "get_character_profile" => {
            let char_name = args
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            // 精确查找角色
            let entries = read_all_knowledge_entries(project_path);
            let character = entries
                .iter()
                .find(|e| e.category == "character" && e.name == char_name);
            match character {
                Some(ch) => {
                    let mut profile = serde_json::json!({
                        "name": ch.name,
                        "description": ch.description,
                        "attributes": ch.attributes,
                        "first_appearance": ch.first_appearance,
                    });
                    // 附加最新状态
                    if let Ok(Some(state)) =
                        get_latest_character_state(project_path.to_string(), char_name.clone())
                            .await
                    {
                        profile["latest_state"] = serde_json::json!({
                            "chapter": state.chapter_ref,
                            "emotional_state": state.snapshot.emotional_state,
                            "physical_state": state.snapshot.physical_state,
                            "power_level": state.snapshot.power_level,
                            "location": state.snapshot.location,
                            "key_possessions": state.snapshot.key_possessions,
                            "current_goals": state.snapshot.current_goals,
                            "secrets_known": state.snapshot.secrets_known,
                        });
                    }
                    serde_json::to_string_pretty(&profile).unwrap_or_else(|_| "{}".to_string())
                }
                None => format!("未找到名为「{}」的角色", char_name),
            }
        }
        "get_character_state" => {
            let char_name = args
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            let chapter = read_non_empty_string(args, "chapter");

            if let Some(ch_ref) = chapter {
                // 查找特定章节的状态
                let states = read_all_character_states(project_path);
                let state = states
                    .iter()
                    .find(|s| s.character_name == char_name && s.chapter_ref == ch_ref);
                match state {
                    Some(s) => serde_json::to_string_pretty(s).unwrap_or_else(|_| "{}".to_string()),
                    None => format!("未找到「{}」在「{}」的状态记录", char_name, ch_ref),
                }
            } else {
                // 返回最新状态
                match get_latest_character_state(project_path.to_string(), char_name.clone()).await
                {
                    Ok(Some(s)) => {
                        serde_json::to_string_pretty(&s).unwrap_or_else(|_| "{}".to_string())
                    }
                    Ok(None) => format!("未找到「{}」的状态记录", char_name),
                    Err(e) => format!("Error: {}", e),
                }
            }
        }
        "get_character_relationships" => {
            let char_name = args
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            let entries = read_all_knowledge_entries(project_path);
            let rels: Vec<_> = entries
                .iter()
                .filter(|e| e.category == "relationship")
                .filter(|e| {
                    let attrs = &e.attributes;
                    let source = attrs
                        .get("source_character")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let target = attrs
                        .get("target_character")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    source == char_name || target == char_name
                })
                .collect();

            if rels.is_empty() {
                format!("未找到「{}」的人物关系记录", char_name)
            } else {
                serde_json::to_string_pretty(&rels).unwrap_or_else(|_| "[]".to_string())
            }
        }
        "get_active_plot_threads" => {
            let status_filter = read_non_empty_string(args, "status_filter");
            let entries = read_all_knowledge_entries(project_path);
            let threads: Vec<_> = entries
                .iter()
                .filter(|e| e.category == "plot_thread")
                .filter(|e| {
                    let status = e
                        .attributes
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("active");
                    if let Some(ref filter) = status_filter {
                        status == filter
                    } else {
                        status != "abandoned"
                    }
                })
                .collect();

            if threads.is_empty() {
                "当前没有活跃的伏笔/剧情线".to_string()
            } else {
                serde_json::to_string_pretty(&threads).unwrap_or_else(|_| "[]".to_string())
            }
        }
        "get_timeline" => {
            let timeline_name = read_non_empty_string(args, "timeline_name")
                .unwrap_or_else(|| "主线时间轴".to_string());
            let last_n = args
                .get("last_n")
                .and_then(|n| n.as_u64())
                .filter(|n| *n > 0)
                .map(|n| n as usize);

            let entries = read_all_knowledge_entries(project_path);
            let timeline = entries
                .iter()
                .find(|e| e.category == "timeline" && e.name == timeline_name);

            match timeline {
                Some(tl) => {
                    if let Some(last_n) = last_n {
                        if let Some(events) = tl.attributes.get("events").and_then(|v| v.as_array())
                        {
                            let start = if events.len() > last_n {
                                events.len() - last_n
                            } else {
                                0
                            };
                            let recent: Vec<_> = events[start..].to_vec();
                            let result = serde_json::json!({
                                "name": tl.name,
                                "description": tl.description,
                                "events": recent,
                                "total_events": events.len(),
                            });
                            return serde_json::to_string_pretty(&result)
                                .unwrap_or_else(|_| "{}".to_string());
                        }
                    }
                    serde_json::to_string_pretty(&tl).unwrap_or_else(|_| "{}".to_string())
                }
                None => format!("未找到名为「{}」的时间线", timeline_name),
            }
        }
        _ => "Unknown tool".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the real HTTP parser without credentials, an app handle,
    // external network access, or the configured live evaluation relay.
    async fn mock_relay(replies: Vec<(u16, &'static str)>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut buf = [0; 1024];
                loop {
                    let count = stream.read(&mut buf).await.unwrap();
                    if count == 0 {
                        return;
                    }
                    request.extend_from_slice(&buf[..count]);
                    if let Some(pos) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..pos]).to_ascii_lowercase();
                        let len: usize = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length: "))
                            .unwrap()
                            .parse()
                            .unwrap();
                        if request.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
                let response = format!("HTTP/1.1 {status} Mock\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        format!("http://{addr}/private/chat/completions")
    }

    async fn headless_request(
        url: &str,
        options: StreamEmitOptions,
    ) -> Result<StreamRoundResult, String> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(4))
            .build()
            .unwrap();
        send_agent_stream(
            None,
            &client,
            url,
            "mock-credential",
            &serde_json::json!({"stream":true, "stream_options":{"include_usage":true}}),
            options,
        )
        .await
    }

    #[tokio::test]
    async fn headless_json_tools_keep_distinct_indices_and_optional_usage() {
        let url = mock_relay(vec![(
            200,
            r#"{
            "choices":[{"message":{"tool_calls":[
                {"id":"a","function":{"name":"list_chapters","arguments":"{}"}},
                {"id":"b","function":{"name":"get_outline","arguments":"{}"}}
            ]}}]
        }"#,
        )])
        .await;
        let result = headless_request(&url, StreamEmitOptions::default())
            .await
            .unwrap();
        assert!(result.usage.is_none());
        assert_eq!(result.tool_calls.len(), 2);
        assert_eq!(result.tool_calls[0].name, "list_chapters");
        assert_eq!(result.tool_calls[1].id, "b");
    }

    #[tokio::test]
    async fn headless_usage_fallback_parses_sse_and_routes_tokens_to_matching_run() {
        use crate::commands::agent_runtime::AgentManager;
        use std::sync::{Arc, Mutex};
        let events = Arc::new(Mutex::new(Vec::new()));
        let manager = AgentManager::default();
        let (cancel, emitter, mut guard) = manager
            .start_headless_run("story".into(), events.clone())
            .unwrap();
        let url = mock_relay(vec![
            (400, "unsupported stream_options"),
            (
                200,
                concat!(
                    "data:{\"choices\":[{\"delta\":{\"content\":\"雾\"}}]}\n\n",
                    "data: {\"choices\":[{\"delta\":{\"content\":\"港\"}}]}\n\n",
                    "data: {\"usage\":{\"total_tokens\":17}}"
                ),
            ),
        ])
        .await;
        let result = headless_request(
            &url,
            StreamEmitOptions {
                cancellation: Some(cancel),
                run_emitter: Some(emitter),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        assert_eq!(result.content, "雾港");
        assert_eq!(result.usage.unwrap().total_tokens, 17);
        guard.finish(serde_json::json!({"status":"completed"}));
        drop(guard);
        let captured = events.lock().unwrap();
        assert_eq!(captured.len(), 3);
        assert_eq!(captured[0].generation_id, "story");
        assert_eq!(captured[1].payload, "港");
        assert_eq!(captured[2].payload["status"], "completed");
    }

    #[tokio::test]
    async fn headless_errors_exclude_service_details_and_manuscript() {
        for (status, body) in [
            (400, "mock-credential manuscript"),
            (200, "data: {\"error\":\"manuscript\"}\n"),
            (200, "data: manuscript\n"),
        ] {
            let url = mock_relay(vec![(status, body)]).await;
            let error = headless_request(&url, StreamEmitOptions::default())
                .await
                .err()
                .unwrap();
            for sensitive in ["private", "127.0.0.1", "mock-credential", "manuscript"] {
                assert!(!error.contains(sensitive));
            }
        }
    }

    #[tokio::test]
    async fn headless_cancellation_interrupts_pending_request() {
        use crate::commands::agent_runtime::AgentManager;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/pending", listener.local_addr().unwrap());
        let manager = AgentManager::default();
        let (cancel, _, _guard) = manager
            .start_headless_run("cancel".into(), Default::default())
            .unwrap();
        let task = tokio::spawn(async move {
            headless_request(
                &url,
                StreamEmitOptions {
                    cancellation: Some(cancel),
                    ..Default::default()
                },
            )
            .await
        });
        let timeout = std::time::Duration::from_secs(2);
        let _pending = tokio::time::timeout(timeout, listener.accept())
            .await
            .unwrap()
            .unwrap();
        manager.cancel_run("cancel");
        let result = tokio::time::timeout(timeout, task).await.unwrap().unwrap();
        assert_eq!(result.err().as_deref(), Some("生成已取消"));
    }

    #[test]
    fn detects_deepseek_reasoner_as_no_tool_model() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.deepseek.com", "deepseek-reasoner");

        assert_eq!(capabilities.flavor, LlmProviderFlavor::DeepSeek);
        assert!(!capabilities.supports_tools);
        assert!(capabilities.omit_temperature);
        assert!(!capabilities.strict_tools);
        assert!(!capabilities.supports_tool_choice);
    }

    #[test]
    fn detects_openai_as_strict_tool_capable() {
        let capabilities = LlmProviderCapabilities::detect("https://api.openai.com/v1", "gpt-4.1");

        assert_eq!(capabilities.flavor, LlmProviderFlavor::OpenAi);
        assert!(capabilities.supports_tools);
        assert!(capabilities.strict_tools);
        assert!(capabilities.supports_tool_choice);
        assert!(capabilities.supports_named_tool_choice);
        assert!(capabilities.supports_parallel_tool_calls);
        assert!(!capabilities.omit_temperature);
        assert!(!capabilities.uses_max_completion_tokens);
    }

    #[test]
    fn detects_openai_reasoning_models_as_sampling_restricted() {
        let capabilities = LlmProviderCapabilities::detect("https://api.openai.com/v1", "o3");

        assert_eq!(capabilities.flavor, LlmProviderFlavor::OpenAi);
        assert!(capabilities.supports_tools);
        assert!(capabilities.strict_tools);
        assert!(capabilities.omit_temperature);
        assert!(capabilities.uses_max_completion_tokens);
    }

    #[test]
    fn gpt_model_on_custom_endpoint_stays_conservative() {
        let capabilities = LlmProviderCapabilities::detect("https://gateway.local/v1", "gpt-5");

        assert_eq!(capabilities.flavor, LlmProviderFlavor::OpenAiCompatible);
        assert!(capabilities.supports_tools);
        assert!(!capabilities.strict_tools);
        assert!(!capabilities.supports_tool_choice);
        assert!(!capabilities.supports_named_tool_choice);
    }

    #[test]
    fn openai_reasoning_body_uses_new_token_field_without_temperature() {
        let capabilities = LlmProviderCapabilities::detect("https://api.openai.com/v1", "o3");
        let body = build_chat_completion_body_with_capabilities(
            "o3".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );

        assert_eq!(body["max_completion_tokens"], serde_json::json!(1024));
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn compatible_gateway_body_keeps_legacy_token_field() {
        let capabilities = LlmProviderCapabilities::detect("https://gateway.local/v1", "gpt-5");
        let body = build_chat_completion_body_with_capabilities(
            "gpt-5".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );

        assert_eq!(body["max_tokens"], serde_json::json!(1024));
        assert!(body.get("max_completion_tokens").is_none());
        assert_eq!(body["temperature"], serde_json::json!(0.7));
    }

    #[test]
    fn streaming_body_requests_usage_metrics() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.deepseek.com", "deepseek-chat");
        let body = build_chat_completion_body_with_capabilities(
            "deepseek-chat".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );

        assert_eq!(
            body["stream_options"],
            serde_json::json!({ "include_usage": true })
        );
    }

    #[test]
    fn token_usage_parser_reads_openai_cached_tokens() {
        let json = serde_json::json!({
            "model": "gpt-5",
            "usage": {
                "prompt_tokens": 2000,
                "completion_tokens": 300,
                "total_tokens": 2300,
                "prompt_tokens_details": { "cached_tokens": 1536 },
                "completion_tokens_details": { "reasoning_tokens": 64 }
            }
        });

        let usage = parse_token_usage_from_response(
            &json,
            "https://api.openai.com/v1/chat/completions",
            "gpt-5",
            "test",
        )
        .expect("usage should parse");

        assert_eq!(usage.provider, "openai");
        assert_eq!(usage.prompt_tokens, 2000);
        assert_eq!(usage.completion_tokens, 300);
        assert_eq!(usage.cache_read_tokens, 1536);
        assert_eq!(usage.cached_tokens, 1536);
        assert_eq!(usage.cache_miss_tokens, 464);
        assert_eq!(usage.cache_write_tokens, 464);
        assert_eq!(usage.reasoning_tokens, 64);
    }

    #[test]
    fn token_usage_parser_reads_deepseek_cache_fields() {
        let json = serde_json::json!({
            "model": "deepseek-chat",
            "usage": {
                "prompt_tokens": 10000,
                "completion_tokens": 1200,
                "total_tokens": 11200,
                "prompt_cache_hit_tokens": 8192,
                "prompt_cache_miss_tokens": 1808
            }
        });

        let usage = parse_token_usage_from_response(
            &json,
            "https://api.deepseek.com/chat/completions",
            "deepseek-chat",
            "test",
        )
        .expect("usage should parse");

        assert_eq!(usage.provider, "deepseek");
        assert_eq!(usage.cache_read_tokens, 8192);
        assert_eq!(usage.cached_tokens, 8192);
        assert_eq!(usage.cache_miss_tokens, 1808);
        assert_eq!(usage.cache_write_tokens, 1808);
    }

    #[test]
    fn token_usage_parser_reads_cache_read_and_write_aliases() {
        let json = serde_json::json!({
            "model": "compatible-model",
            "usage": {
                "input_tokens": 5000,
                "output_tokens": 500,
                "cache_read_input_tokens": 3072,
                "cache_creation_input_tokens": 1024
            }
        });

        let usage = parse_token_usage_from_response(
            &json,
            "https://example.com/v1/chat/completions",
            "compatible-model",
            "test",
        )
        .expect("usage should parse");

        assert_eq!(usage.prompt_tokens, 5000);
        assert_eq!(usage.completion_tokens, 500);
        assert_eq!(usage.cache_read_tokens, 3072);
        assert_eq!(usage.cached_tokens, 3072);
        assert_eq!(usage.cache_miss_tokens, 1928);
        assert_eq!(usage.cache_write_tokens, 1024);
    }

    #[test]
    fn stream_usage_compat_error_is_detected() {
        assert!(is_stream_usage_compat_error(
            "Unknown parameter: stream_options.include_usage"
        ));
        assert!(is_stream_usage_compat_error(
            "include_usage is not supported by this model"
        ));
        assert!(!is_stream_usage_compat_error("rate limit exceeded"));
    }

    #[test]
    fn deepseek_regular_endpoint_uses_conservative_tool_options() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.deepseek.com", "deepseek-v4-pro");

        assert_eq!(capabilities.flavor, LlmProviderFlavor::DeepSeek);
        assert!(capabilities.supports_tools);
        assert!(!capabilities.strict_tools);
        assert!(!capabilities.supports_tool_choice);
        assert!(!capabilities.supports_named_tool_choice);
        assert!(!capabilities.supports_parallel_tool_calls);
    }

    #[test]
    fn deepseek_tool_body_omits_tool_choice_for_thinking_mode() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.deepseek.com", "deepseek-v4-pro");
        let mut body = build_chat_completion_body_with_capabilities(
            "deepseek-v4-pro".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert!(body.get("tools").is_some());
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn qwen_tool_body_uses_auto_tool_choice_only() {
        let capabilities = LlmProviderCapabilities::detect(
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "qwen-max",
        );
        let mut body = build_chat_completion_body_with_capabilities(
            "qwen-max".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert_eq!(capabilities.flavor, LlmProviderFlavor::Qwen);
        assert!(capabilities.supports_tool_choice);
        assert!(!capabilities.supports_named_tool_choice);
        assert!(capabilities.preserve_reasoning_content);
        assert_eq!(body["tool_choice"], serde_json::json!("auto"));
        assert_eq!(body["parallel_tool_calls"], serde_json::json!(false));
    }

    #[test]
    fn minimax_tool_body_omits_tool_choice() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.minimax.chat/v1", "MiniMax-M1");
        let mut body = build_chat_completion_body_with_capabilities(
            "MiniMax-M1".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert_eq!(capabilities.flavor, LlmProviderFlavor::MiniMax);
        assert!(body.get("tools").is_some());
        assert!(body.get("tool_choice").is_none());
    }

    #[test]
    fn kimi_tool_body_uses_auto_tool_choice_without_named_choice() {
        let capabilities =
            LlmProviderCapabilities::detect("https://api.moonshot.cn/v1", "kimi-k2-0711-preview");
        let mut body = build_chat_completion_body_with_capabilities(
            "kimi-k2-0711-preview".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert_eq!(capabilities.flavor, LlmProviderFlavor::Kimi);
        assert!(capabilities.supports_tool_choice);
        assert!(!capabilities.supports_named_tool_choice);
        assert!(capabilities.preserve_reasoning_content);
        assert_eq!(body["tool_choice"], serde_json::json!("auto"));
    }

    #[test]
    fn xai_tool_body_keeps_named_tool_choice() {
        let capabilities = LlmProviderCapabilities::detect("https://api.x.ai/v1", "grok-4");
        let mut body = build_chat_completion_body_with_capabilities(
            "grok-4".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert_eq!(capabilities.flavor, LlmProviderFlavor::XAi);
        assert!(capabilities.supports_named_tool_choice);
        assert_eq!(
            body["tool_choice"],
            serde_json::json!({
                "type": "function",
                "function": { "name": "prepare_chapter_context" }
            })
        );
        assert_eq!(body["parallel_tool_calls"], serde_json::json!(false));
    }

    #[test]
    fn openai_tool_body_keeps_named_tool_choice() {
        let capabilities = LlmProviderCapabilities::detect("https://api.openai.com/v1", "gpt-4.1");
        let mut body = build_chat_completion_body_with_capabilities(
            "gpt-4.1".to_string(),
            serde_json::json!([]),
            0.7,
            1024,
            true,
            None,
            capabilities,
        );
        let tools = build_standard_tools("think", capabilities.strict_tools, true);

        attach_tools_to_body(
            &mut body,
            tools,
            capabilities,
            Some("prepare_chapter_context"),
        );

        assert_eq!(
            body["tool_choice"],
            serde_json::json!({
                "type": "function",
                "function": { "name": "prepare_chapter_context" }
            })
        );
    }

    #[test]
    fn assistant_tool_message_preserves_reasoning_only_when_requested() {
        let tool_calls = vec![ToolCallTracker {
            id: "call_1".to_string(),
            name: "prepare_chapter_context".to_string(),
            arguments: "{}".to_string(),
        }];

        let deepseek_message =
            build_assistant_tool_message("", "thinking trace", &tool_calls, true);
        let generic_message =
            build_assistant_tool_message("", "thinking trace", &tool_calls, false);

        assert_eq!(
            deepseek_message["reasoning_content"],
            serde_json::json!("thinking trace")
        );
        assert!(generic_message.get("reasoning_content").is_none());
    }

    #[test]
    fn strict_context_pack_tool_uses_closed_schema() {
        let tools = build_standard_tools("think", true, true);
        let context_tool = tools
            .as_array()
            .and_then(|items| {
                items.iter().find(|tool| {
                    tool["function"]["name"]
                        .as_str()
                        .map(|name| name == "prepare_chapter_context")
                        .unwrap_or(false)
                })
            })
            .expect("prepare_chapter_context tool should exist");

        assert_eq!(context_tool["function"]["strict"], serde_json::json!(true));
        assert_eq!(
            context_tool["function"]["parameters"]["additionalProperties"],
            serde_json::json!(false)
        );
        assert!(context_tool["function"]["parameters"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "volume_title"));
    }

    #[test]
    fn generic_compatible_tools_do_not_force_strict_fields() {
        let capabilities = LlmProviderCapabilities::detect("https://example.com/v1", "custom");
        let tools = build_standard_tools("think", capabilities.strict_tools, true);
        let context_tool = &tools.as_array().unwrap()[0];

        assert_eq!(capabilities.flavor, LlmProviderFlavor::OpenAiCompatible);
        assert!(!capabilities.strict_tools);
        assert!(context_tool["function"].get("strict").is_none());
        assert!(context_tool["function"]["parameters"]
            .get("additionalProperties")
            .is_none());
    }

    #[test]
    fn streaming_utf8_decoder_preserves_split_multibyte_chars() {
        let input = "不是自己的眨眼，海风还在。";
        let bytes = input.as_bytes();
        let split_at = input.find('自').expect("sample should contain target char") + 1;
        let mut decoder = StreamingUtf8Decoder::new();

        let mut output = String::new();
        output.push_str(&decoder.push(&bytes[..split_at]).unwrap());
        output.push_str(&decoder.push(&bytes[split_at..]).unwrap());
        decoder.finish().unwrap();

        assert_eq!(output, input);
        assert!(!output.contains('\u{FFFD}'));
    }

    #[test]
    fn responses_url_normalizes_base_and_full_endpoints() {
        assert_eq!(
            normalize_responses_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            normalize_responses_url("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(
            normalize_responses_url("https://api.openai.com/v1/responses"),
            "https://api.openai.com/v1/responses"
        );
    }

    #[test]
    fn responses_body_splits_instructions_and_input_messages() {
        let body = build_responses_body(
            "gpt-5".to_string(),
            serde_json::json!([
                { "role": "system", "content": "system rules" },
                { "role": "developer", "content": "developer rules" },
                { "role": "user", "content": "hello" },
                { "role": "assistant", "content": "hi" }
            ]),
            32000,
            true,
        );

        assert_eq!(body["model"], serde_json::json!("gpt-5"));
        assert_eq!(body["stream"], serde_json::json!(true));
        assert_eq!(body["max_output_tokens"], serde_json::json!(32000));
        assert_eq!(
            body["instructions"],
            serde_json::json!("system rules\n\ndeveloper rules")
        );
        assert_eq!(
            body["input"],
            serde_json::json!([
                { "role": "user", "content": "hello" },
                { "role": "assistant", "content": "hi" }
            ])
        );
    }

    #[test]
    fn responses_delta_parser_reads_event_name_and_type_fallback() {
        let named = serde_json::json!({ "delta": "hello" });
        let typed = serde_json::json!({
            "type": "response.output_text.delta",
            "delta": " world"
        });

        assert_eq!(
            extract_responses_text_delta(Some("response.output_text.delta"), &named),
            Some("hello".to_string())
        );
        assert_eq!(
            extract_responses_text_delta(None, &typed),
            Some(" world".to_string())
        );
    }

    #[test]
    fn responses_usage_parser_reads_nested_response_usage() {
        let event = serde_json::json!({
            "type": "response.completed",
            "response": {
                "model": "gpt-5",
                "usage": {
                    "input_tokens": 1000,
                    "output_tokens": 200,
                    "input_tokens_details": { "cached_tokens": 640 },
                    "output_tokens_details": { "reasoning_tokens": 32 }
                }
            }
        });

        let usage = parse_token_usage_from_responses_event(
            &event,
            "https://api.openai.com/v1/responses",
            "fallback-model",
            "responses-test",
        )
        .expect("Responses usage should parse");

        assert_eq!(usage.provider, "openai");
        assert_eq!(usage.model, "gpt-5");
        assert_eq!(usage.prompt_tokens, 1000);
        assert_eq!(usage.completion_tokens, 200);
        assert_eq!(usage.cache_read_tokens, 640);
        assert_eq!(usage.cache_write_tokens, 360);
        assert_eq!(usage.reasoning_tokens, 32);
    }
}
