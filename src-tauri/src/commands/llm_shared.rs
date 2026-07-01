use std::collections::HashMap;
use futures_util::StreamExt;
use tauri::Emitter;

use super::knowledge::{search_knowledge, read_all_knowledge_entries};
use super::outline::load_outline;
use super::chapter::{list_chapters, read_chapter};
use super::summaries::{list_summaries, read_summary};
use super::character_state::{read_all_character_states, get_latest_character_state};

/// OpenAI-compatible 服务端点的规范化结果。
///
/// 当前只支持 OpenAI Chat Completions 兼容协议；Anthropic native Messages API
/// 的鉴权、路径和流式事件都不同，后续应作为独立 provider 适配器接入。
#[derive(Debug, Clone)]
pub struct OpenAiCompatibleEndpoint {
    pub chat_url: String,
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
                if trimmed.is_empty() { None } else { Some(trimmed) }
            }),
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
    } else if raw.ends_with("/chat") {
        raw.trim_end_matches("/chat").to_string()
    } else {
        raw
    };

    OpenAiCompatibleEndpoint {
        chat_url: format!("{}/chat/completions", base_url),
        models_url: format!("{}/models", base_url),
    }
}

/// 规范化端点 URL，确保以 `/chat/completions` 结尾
pub fn normalize_chat_url(endpoint: &str) -> String {
    normalize_openai_compatible_endpoint(endpoint).chat_url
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
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "temperature": temperature,
        "max_tokens": max_tokens,
        "stream": stream,
    });

    if let Some(format) = response_format {
        body["response_format"] = format;
    }

    body
}

/// 根据用户设置为 reqwest 客户端附加代理。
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

    let proxy = reqwest::Proxy::all(proxy_url)
        .map_err(|e| format!("代理配置无效: {}", e))?;
    Ok(builder.proxy(proxy))
}

/// 创建可配置代理的 HTTP 客户端。
pub fn build_http_client(
    timeout: Option<std::time::Duration>,
    proxy_config: &LlmProxyConfig,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30));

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

/// 发送流式请求并解析 SSE 响应，通过 Tauri 事件逐 token 推送。
/// 返回累积的 content、reasoning_content 及工具调用列表。
pub async fn send_streaming_request(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    body: &serde_json::Value,
) -> Result<StreamRoundResult, String> {
    eprintln!("[llm_shared] send_streaming_request -> POST {}", api_url);

    let response = client
        .post(api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(body)
        .send()
        .await
        .map_err(|e| {
            eprintln!("[llm_shared] 连接失败: {}", e);
            let msg = format!("请求失败: {}", e);
            emit_llm_error(app, &msg);
            msg
        })?;

    eprintln!("[llm_shared] HTTP 状态: {}", response.status());

    if !response.status().is_success() {
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        let err = format!("API 错误 HTTP {}: {}", status, body_text);
        eprintln!("[llm_shared] API 报错: {} - {}", status, body_text);
        emit_llm_error(app, &body_text);
        return Err(err);
    }

    let mut stream = response.bytes_stream();
    let mut buffer = String::new();
    let mut tool_calls_map: HashMap<usize, ToolCallTracker> = HashMap::new();
    let mut content = String::new();
    let mut reasoning_content = String::new();

    let read_timeout = std::time::Duration::from_secs(120); // 单个 chunk 读取超时
    let mut is_done = false;
    loop {
        if is_done { break; }
        let chunk_future = stream.next();
        let chunk_result = match tokio::time::timeout(read_timeout, chunk_future).await {
            Ok(Some(result)) => result,
            Ok(None) => break, // 流正常结束
            Err(_) => {
                // 超时：超过 120 秒未收到任何数据
                let has_data = !content.is_empty() || !reasoning_content.is_empty() || !tool_calls_map.is_empty();
                if has_data {
                    // 已有部分数据，视为流意外中断但保留已有内容
                    eprintln!("[llm_shared] 读取超时但已有部分数据，视为完成");
                    break;
                } else {
                    return Err("STALL: 服务端超过120秒无响应数据".to_string());
                }
            }
        };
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
                                    // 思维链 token 单独事件，不混入 chat-token 以免污染 <story> 标签检测
                                    let _ = app.emit("chat-reasoning", r.to_string());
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
    _reasoning_content: &str,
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

    serde_json::json!({
        "role": "assistant",
        "content": if content.is_empty() { serde_json::json!("") } else { serde_json::json!(content) },
        "tool_calls": mapped
    })
}

/// 构建标准 tool 响应消息；严格兼容端只需要 tool_call_id 与 content。
pub fn build_tool_result_message(tool_call_id: &str, content: String) -> serde_json::Value {
    serde_json::json!({
        "role": "tool",
        "tool_call_id": tool_call_id,
        "content": content
    })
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
        },
        {
            "type": "function",
            "function": {
                "name": "get_character_profile",
                "description": "获取某个角色的完整人物档案，包括外貌、性格、说话风格、人物弧光、能力设定和背景故事等详细信息。比 search_knowledge 更精确，专门用于获取角色的结构化设定。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "角色名称（精确匹配）" }
                    },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_character_state",
                "description": "获取某个角色在指定章节（或最新）的状态快照，包括情绪、身体状态、实力等级、持有物品、所在位置、当前目标和已知秘密。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "角色名称" },
                        "chapter": { "type": "string", "description": "章节引用（可选，不传则返回最新状态）" }
                    },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_character_relationships",
                "description": "获取某个角色的所有人物关系列表，包括关系类型、关系动态和演变历程。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "角色名称" }
                    },
                    "required": ["name"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_active_plot_threads",
                "description": "获取当前所有活跃的伏笔/剧情线列表，包括状态、优先级、线索推进历程和关联角色。帮助你在写作时注意推进或呼应已有伏笔。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "status_filter": { "type": "string", "description": "可选状态过滤：planted/active/partially_resolved/resolved（默认返回所有非abandoned状态）" }
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_timeline",
                "description": "获取故事时间线上的事件记录，用于确保时间和地点的连续性。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "timeline_name": { "type": "string", "description": "时间线名称（默认为'主线时间轴'）" },
                        "last_n": { "type": "integer", "description": "只返回最近N个事件（默认返回全部）" }
                    }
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
        "get_character_profile" => {
            let char_name = args.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            // 精确查找角色
            let entries = read_all_knowledge_entries(project_path);
            let character = entries.iter().find(|e| e.category == "character" && e.name == char_name);
            match character {
                Some(ch) => {
                    let mut profile = serde_json::json!({
                        "name": ch.name,
                        "description": ch.description,
                        "attributes": ch.attributes,
                        "first_appearance": ch.first_appearance,
                    });
                    // 附加最新状态
                    if let Ok(Some(state)) = get_latest_character_state(project_path.to_string(), char_name.clone()).await {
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
                },
                None => format!("未找到名为「{}」的角色", char_name)
            }
        },
        "get_character_state" => {
            let char_name = args.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let chapter = args.get("chapter").and_then(|c| c.as_str()).map(|s| s.to_string());

            if let Some(ch_ref) = chapter {
                // 查找特定章节的状态
                let states = read_all_character_states(project_path);
                let state = states.iter().find(|s| s.character_name == char_name && s.chapter_ref == ch_ref);
                match state {
                    Some(s) => serde_json::to_string_pretty(s).unwrap_or_else(|_| "{}".to_string()),
                    None => format!("未找到「{}」在「{}」的状态记录", char_name, ch_ref)
                }
            } else {
                // 返回最新状态
                match get_latest_character_state(project_path.to_string(), char_name.clone()).await {
                    Ok(Some(s)) => serde_json::to_string_pretty(&s).unwrap_or_else(|_| "{}".to_string()),
                    Ok(None) => format!("未找到「{}」的状态记录", char_name),
                    Err(e) => format!("Error: {}", e)
                }
            }
        },
        "get_character_relationships" => {
            let char_name = args.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let entries = read_all_knowledge_entries(project_path);
            let rels: Vec<_> = entries.iter()
                .filter(|e| e.category == "relationship")
                .filter(|e| {
                    let attrs = &e.attributes;
                    let source = attrs.get("source_character").and_then(|v| v.as_str()).unwrap_or("");
                    let target = attrs.get("target_character").and_then(|v| v.as_str()).unwrap_or("");
                    source == char_name || target == char_name
                })
                .collect();

            if rels.is_empty() {
                format!("未找到「{}」的人物关系记录", char_name)
            } else {
                serde_json::to_string_pretty(&rels).unwrap_or_else(|_| "[]".to_string())
            }
        },
        "get_active_plot_threads" => {
            let status_filter = args.get("status_filter").and_then(|s| s.as_str()).map(|s| s.to_string());
            let entries = read_all_knowledge_entries(project_path);
            let threads: Vec<_> = entries.iter()
                .filter(|e| e.category == "plot_thread")
                .filter(|e| {
                    let status = e.attributes.get("status").and_then(|v| v.as_str()).unwrap_or("active");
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
        },
        "get_timeline" => {
            let timeline_name = args.get("timeline_name").and_then(|n| n.as_str()).unwrap_or("主线时间轴").to_string();
            let last_n = args.get("last_n").and_then(|n| n.as_u64()).map(|n| n as usize);

            let entries = read_all_knowledge_entries(project_path);
            let timeline = entries.iter().find(|e| e.category == "timeline" && e.name == timeline_name);

            match timeline {
                Some(tl) => {
                    if let Some(last_n) = last_n {
                        if let Some(events) = tl.attributes.get("events").and_then(|v| v.as_array()) {
                            let start = if events.len() > last_n { events.len() - last_n } else { 0 };
                            let recent: Vec<_> = events[start..].to_vec();
                            let result = serde_json::json!({
                                "name": tl.name,
                                "description": tl.description,
                                "events": recent,
                                "total_events": events.len(),
                            });
                            return serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                        }
                    }
                    serde_json::to_string_pretty(&tl).unwrap_or_else(|_| "{}".to_string())
                },
                None => format!("未找到名为「{}」的时间线", timeline_name)
            }
        },
        _ => "Unknown tool".to_string()
    }
}
