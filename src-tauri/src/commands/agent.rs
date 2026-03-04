use tauri::Emitter;
use std::path::Path;
use uuid::Uuid;
use chrono::Local;

use super::common::GenericResult;
use super::summaries::{read_summary_store, write_summary_store, list_summaries, read_summary, TieredSummary};
use super::knowledge::search_knowledge;
use super::outline::load_outline;
use super::chapter::{list_chapters, read_chapter};

#[derive(Default, Debug, Clone)]
struct ToolCallTracker {
    id: String,
    name: String,
    arguments: String,
}

// 内部辅助：调用 LLM 获取 JSON
async fn call_llm_json(endpoint: &str, api_key: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let mut api_url = endpoint.trim_end_matches('/').to_string();
    if !api_url.ends_with("/chat/completions") {
        api_url = format!("{}/chat/completions", api_url.strip_suffix("/chat").unwrap_or(&api_url));
    }

    let client = reqwest::Client::new();
    let res = client.post(&api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .json(body)
        .send().await
        .map_err(|e| format!("请求发送失败: {}", e))?;

    if !res.status().is_success() {
        let status = res.status();
        let err_text = res.text().await.unwrap_or_default();
        return Err(format!("LLM API 报错 ({}): {}", status, err_text));
    }

    res.json().await.map_err(|e| format!("JSON 解析失败: {}", e))
}

/// 核心生成逻辑：支持 T1/T2/T3 不同级联的摘要生成，采用 Agentic 模式
#[tauri::command]
pub async fn generate_tiered_summary(
    app: tauri::AppHandle,
    project_path: String,
    volume: String,
    tier: u8,
    start_chapter: usize,
    end_chapter: usize,
    sub_summary_ids: Vec<String>,
    endpoint: String,
    api_key: String,
    model: String,
) -> Result<GenericResult, String> {
    // 1. 收集素材
    let mut source_content = String::new();

    let title = if tier == 1 {
        // T1: 直接读取章节
        let chapters_dir = Path::new(&project_path).join("chapters").join(&volume);
        if !chapters_dir.exists() {
            return Ok(GenericResult { success: false, data: None, error: Some("卷目录不存在".to_string()) });
        }
        let mut chapter_files: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(&chapters_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().map_or(false, |e| e == "md") {
                    chapter_files.push(path);
                }
            }
        }
        chapter_files.sort();

        let start_idx = (start_chapter.max(1) - 1).min(chapter_files.len());
        let end_idx = end_chapter.min(chapter_files.len());
        if start_idx >= end_idx {
            return Ok(GenericResult { success: false, data: None, error: Some("章节范围无效".to_string()) });
        }

        for (i, path) in chapter_files[start_idx..end_idx].iter().enumerate() {
            let fname = path.file_stem().unwrap_or_default().to_string_lossy();
            let content = std::fs::read_to_string(path).unwrap_or_default();
            source_content.push_str(&format!("\n\n--- 第{}章「{}」---\n{}", start_chapter + i, fname, content));
        }
        format!("{} 第{}~{}章 阶段简报", volume, start_chapter, end_chapter)
    } else {
        // T2/T3: 读取下级摘要数据
        let store = read_summary_store(&project_path);
        for id in &sub_summary_ids {
            if let Some(s) = store.summaries.iter().find(|x| x.id == *id) {
                source_content.push_str(&format!("\n\n--- 子摘要 [{}] ---\n{}\n", s.title, s.content));
            }
        }
        if tier == 2 {
            format!("{} 第{}~{}章 卷期提纲", volume, start_chapter, end_chapter)
        } else {
            format!("{} 全卷终极卷理", volume)
        }
    };

    if source_content.is_empty() {
        return Ok(GenericResult { success: false, data: None, error: Some("未找到有效素材进行总结".to_string()) });
    }

    if source_content.len() > 300000 {
        let mut end = 300000;
        while end > 0 && !source_content.is_char_boundary(end) {
            end -= 1;
        }
        source_content = source_content[..end].to_string();
        source_content.push_str("\n\n...(内容过长，已截断)");
    }

    // 2. 准备 Agent
    let tier_desc = match tier {
        1 => "Tier 1: 5章左右的碎片简报。关注微观动作、即时情感、新出现的线索。",
        2 => "Tier 2: 20-30章的卷期提纲。关注中线剧情弧的转折、核心矛盾演进。",
        3 => "Tier 3: 卷级终极卷宗。流水账式的宏观脉络，涵盖整卷主线，并索引本卷核心实体。",
        _ => "未知层级"
    };

    let system_prompt = format!(
        r#"你是一个专业的小说资深编辑。你正在为长篇小说《{}》生成 {}（层级 Tier {}）。
你的目标是提炼出极其精准、有条理的摘要，作为后续写作和 AI 记忆的核心依据。

## 当前层级定义
{}

## 必选工具使用规范
1. **核实身份**：如果在阅读素材时发现重要角色或设定，必须调用 `search_knowledge` 工具核实其在知识库中的既定属性，确保总结不偏离设定。
2. **逻辑推演**：必须先调用 `think_out_loud` 记录你的分析思路（如：本卷核心转折点是某角色的死亡，需要核实其死亡影响）。

## 输出格式要求 (Markdown)
## 核心剧情
（微观/宏观事件梳理）
## 人物动态
（主要人物状态与关系演变）
## 伏笔与线索
（本阶段埋下或解开的扣子）
{}
"#,
        volume, title, tier, tier_desc,
        if tier == 3 { "## 核心知识库索引\n（本卷关联的重点词条列表，如：[沈听澜] - 江南决战等）" } else { "" }
    );

    let user_prompt = format!(
        r#"以下是原始素材内容，请根据系统指令进行提炼：

{}
"#,
        source_content
    );

    let mut messages = vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_prompt})
    ];

    let mut final_content = String::new();
    let mut current_round = 0;
    let max_rounds = 5;

    while current_round < max_rounds {
        current_round += 1;
        let _ = app.emit("kb-extract-progress", format!("🧠 Summary Agent 正在进行第 {}/{} 轮深度分析...", current_round, max_rounds));

        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": [
                {
                    "type": "function",
                    "function": {
                        "name": "think_out_loud",
                        "description": "记录内在思考过程和接下来的查证计划",
                        "parameters": {
                            "type": "object",
                            "properties": {
                                "thought": { "type": "string", "description": "你的思考内容" }
                            },
                            "required": ["thought"]
                        }
                    }
                },
                {
                    "type": "function",
                    "function": {
                        "name": "search_knowledge",
                        "description": "搜索知识库以核实设定",
                        "parameters": {
                            "type": "object",
                            "properties": {
                                "query": { "type": "string", "description": "关键词" },
                                "category": { "type": "string", "enum": ["characters", "factions", "locations", "items", "system_rules", "worldview_elements", "historical_events", "relationships"], "description": "分类" }
                            },
                            "required": ["query"]
                        }
                    }
                }
            ],
            "tool_choice": "auto"
        });

        let response_json = match call_llm_json(&endpoint, &api_key, &body).await {
            Ok(json) => json,
            Err(e) => return Ok(GenericResult { success: false, data: None, error: Some(format!("LLM 请求失败: {}", e)) })
        };

        let choice = &response_json["choices"][0];
        let message = &choice["message"];

        if let Some(content) = message["content"].as_str() {
            if !content.is_empty() {
                final_content = content.to_string();
            }
        }

        if message["tool_calls"].is_null() {
            break;
        }

        messages.push(message.clone());

        for tool_call in message["tool_calls"].as_array().unwrap() {
            let func_name = tool_call["function"]["name"].as_str().unwrap();
            let args_str = tool_call["function"]["arguments"].as_str().unwrap();
            let args: serde_json::Value = serde_json::from_str(args_str).unwrap_or_default();

            let tool_res = match func_name {
                "think_out_loud" => {
                    let t = args["thought"].as_str().unwrap_or("");
                    let _ = app.emit("kb-extract-progress", format!("🧠 Summary 思考: {}", t));
                    "OK. 思考已记录。".to_string()
                },
                "search_knowledge" => {
                    let q = args["query"].as_str().unwrap_or("");
                    let cat = args["category"].as_str().map(|s| s.to_string());
                    let _ = app.emit("kb-extract-progress", format!("🔍 Summary 核实设定: {}", q));
                    match search_knowledge(project_path.clone(), q.to_string(), cat).await {
                        Ok(res) => serde_json::to_string(&res).unwrap_or_default(),
                        Err(e) => format!("Error: {}", e)
                    }
                },
                _ => "Unknown tool".to_string()
            };

            messages.push(serde_json::json!({
                "role": "tool",
                "tool_call_id": tool_call["id"],
                "content": tool_res
            }));
        }
    }

    if final_content.is_empty() {
        return Ok(GenericResult { success: false, data: None, error: Some("AI 未能生成有效的摘要内容".to_string()) });
    }

    // 3. 保存入库
    let mut store = read_summary_store(&project_path);
    let new_summary = TieredSummary {
        id: Uuid::new_v4().to_string(),
        volume: volume.clone(),
        tier,
        start_chapter,
        end_chapter,
        title,
        content: final_content,
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        sub_summary_ids,
    };
    store.summaries.push(new_summary.clone());
    write_summary_store(&project_path, &store)?;

    let _ = app.emit("chat-done", "summary_complete");

    Ok(GenericResult {
        success: true,
        data: Some(new_summary.id),
        error: None,
    })
}

/// AI 写作 Agent — 支持工具调用的流式写作
#[tauri::command]
pub async fn agent_write(
    app: tauri::AppHandle,
    project_path: String,
    endpoint: String,
    api_key: String,
    model: String,
    system_prompt: String,
    user_prompt: String,
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    max_tool_rounds: Option<u32>,
) -> Result<GenericResult, String> {
    let mut messages = vec![
        serde_json::json!({"role": "system", "content": system_prompt}),
        serde_json::json!({"role": "user", "content": user_prompt}),
    ];
    let rounds = max_tool_rounds.unwrap_or(5);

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
                "description": "【写作前必用】在动笔写小说正文之前，请务必先调用此工具进行深度思考。内容应包括：1. 对已有大纲和前文设定的核心梳理；2. 本章要解决的伏笔或新引入冲突的分析；3. 详细的写作大纲规划。严禁在生成最终小说正文时混入这些推演文字。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "thought": { "type": "string", "description": "你的内部思考、前文回顾、逻辑分析及接下来的写作计划。" }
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
        let mut full_content = String::new();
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
                                        full_content.push_str(content);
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
                    let _ = app.emit("chat-done", format!("流读取错误: {}", e));
                    return Err(format!("流中断: {}", e));
                }
            }
        }

        final_content.push_str(&full_content);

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
                    "function": {
                        "name": t.name,
                        "arguments": t.arguments
                    }
                }));
            }

            let mut assistant_msg = serde_json::json!({
                "role": "assistant",
                "content": if full_content.is_empty() { serde_json::json!("") } else { serde_json::json!(full_content) },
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
                    "search_knowledge" => {
                        let query = args.get("query").and_then(|q| q.as_str()).unwrap_or("未知");
                        let cat = args.get("category").and_then(|c| c.as_str()).unwrap_or("");
                        let cat_label = match cat {
                            "characters" => "角色",
                            "factions" => "势力",
                            "locations" => "地点",
                            "items" => "物品",
                            "system_rules" => "力量体系",
                            "worldview_elements" => "世界观",
                            "historical_events" => "历史事件",
                            "relationships" => "人物关系",
                            _ => "全部分类"
                        };
                        format!("正在查阅知识库「{}」—— 搜索关键词：{}", cat_label, query)
                    },
                    "get_outline" => "正在通读整本小说大纲，掌握全局剧情脉络...".to_string(),
                    "list_chapters" => "正在检索已完成的章节列表...".to_string(),
                    "read_chapter" => {
                        let vol = args.get("volume").and_then(|v| v.as_str()).unwrap_or("未知卷");
                        let fname = args.get("filename").and_then(|f| f.as_str()).unwrap_or("未知章节");
                        format!("正在回顾前文：{} / {}", vol, fname.trim_end_matches(".md"))
                    },
                    "list_arc_summaries" => "正在检索可用的弧摘要列表...".to_string(),
                    "read_arc_summary" => {
                        let fname = args.get("filename").and_then(|f| f.as_str()).unwrap_or("未知摘要");
                        format!("正在阅读弧摘要：{}", fname.trim_end_matches(".md"))
                    },
                    "think_out_loud" => {
                        let thought = args.get("thought").and_then(|t| t.as_str()).unwrap_or("正在思考...");
                        format!("AI 思考中：{}", thought)
                    },
                    _ => format!("正在执行: {}", t.name)
                };
                let _ = app.emit("agent-action", friendly_msg);

                let result = match t.name.as_str() {
                    "search_knowledge" => {
                        let query = args.get("query").and_then(|q| q.as_str()).unwrap_or("").to_string();
                        let category = args.get("category").and_then(|c| c.as_str()).map(|c| c.to_string());
                        match search_knowledge(project_path.clone(), query, category).await {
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
                        let volume = args.get("volume").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let filename = args.get("filename").and_then(|f| f.as_str()).unwrap_or("").to_string();
                        match read_chapter(project_path.clone(), volume, filename).await {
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
                    "think_out_loud" => {
                        "Ack. Thought recorded. Please proceed with next tool or finish writing.".to_string()
                    },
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
    Ok(GenericResult {
        success: true,
        data: Some(final_content),
        error: None,
    })
}