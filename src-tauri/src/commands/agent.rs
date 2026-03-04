use tauri::Emitter;
use std::path::Path;
use uuid::Uuid;
use chrono::Local;

use super::common::GenericResult;
use super::summaries::{read_summary_store, write_summary_store, TieredSummary};
use super::knowledge::search_knowledge;
use super::llm_shared::{
    normalize_chat_url, build_streaming_client, send_streaming_request,
    build_standard_tools, build_assistant_tool_message, execute_tool,
};

// 内部辅助：调用 LLM 获取 JSON（仅用于 generate_tiered_summary 的非流式请求）
async fn call_llm_json(endpoint: &str, api_key: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    let api_url = normalize_chat_url(endpoint);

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

    let tools = build_standard_tools(
        "【写作前必用】在动笔写小说正文之前，请务必先调用此工具进行深度思考。内容应包括：1. 对已有大纲和前文设定的核心梳理；2. 本章要解决的伏笔或新引入冲突的分析；3. 详细的写作大纲规划。严禁在生成最终小说正文时混入这些推演文字。"
    );

    let api_url = normalize_chat_url(&endpoint);
    let client = build_streaming_client()?;
    let mut final_content = String::new();

    for _round in 0..rounds {
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "temperature": temperature.unwrap_or(0.7),
            "max_tokens": max_tokens.unwrap_or(4096),
            "stream": true
        });

        let result = match send_streaming_request(&app, &client, &api_url, &api_key, &body).await {
            Ok(r) => r,
            Err(e) => {
                let _ = app.emit("chat-done", e.clone());
                return Ok(GenericResult { success: false, data: None, error: Some(e) });
            }
        };

        final_content.push_str(&result.content);

        if result.tool_calls.is_empty() {
            let _ = app.emit("chat-done", "ok");
            return Ok(GenericResult { success: true, data: Some(final_content), error: None });
        }

        messages.push(build_assistant_tool_message(&result.content, &result.reasoning_content, &result.tool_calls));

        for t in &result.tool_calls {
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
                    let sid = args.get("summary_id").and_then(|s| s.as_str()).unwrap_or("未知摘要");
                    format!("正在阅读弧摘要：{}", sid)
                },
                "think_out_loud" => {
                    let thought = args.get("thought").and_then(|t| t.as_str()).unwrap_or("正在思考...");
                    format!("AI 思考中：{}", thought)
                },
                _ => format!("正在执行: {}", t.name)
            };
            let _ = app.emit("agent-action", friendly_msg);

            let tool_result = execute_tool(&t.name, &args, &project_path).await;

            messages.push(serde_json::json!({
                "tool_call_id": t.id,
                "role": "tool",
                "name": t.name,
                "content": tool_result
            }));
        }
    }

    let _ = app.emit("chat-done", "Max rounds reached");
    Ok(GenericResult {
        success: true,
        data: Some(final_content),
        error: None,
    })
}
