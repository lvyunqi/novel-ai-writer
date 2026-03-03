use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tauri::Emitter;
use uuid::Uuid;
use chrono::Local;
use std::fs;

/// 获取可用模型列表的结果
#[derive(Serialize, Deserialize, Debug)]
pub struct FetchModelsResult {
    pub success: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// 项目加载结果
#[derive(Serialize, Deserialize, Debug)]
pub struct LoadProjectResult {
    pub success: bool,
    pub name: String,
    pub path: String,
    pub error: Option<String>,
    pub book_title: Option<String>,
}

#[tauri::command]
pub async fn export_project_to_txt(project_path: String, target_file_path: String) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    // 读取大纲文件获取章节结构和书名
    let outline_data: Option<OutlineData> = if outline_path.exists() {
        if let Ok(content) = fs::read_to_string(&outline_path) {
            serde_yaml::from_str(&content).ok()
        } else {
            None
        }
    } else {
        None
    };

    let outline = match outline_data {
        Some(data) => data,
        None => return Ok(GenericResult { success: false, data: None, error: Some("未找到大纲文件(outline.yaml)，无法按照顺序导出".to_string()) }),
    };

    let mut full_text = String::new();
    let book_title = outline.title.clone();
    let mut author_name = String::new();

    // 尝试读取作者名（从 config.yaml）
    let config_path = Path::new(&project_path).join("config").join("config.yaml");
    if config_path.exists() {
        if let Ok(config_content) = fs::read_to_string(&config_path) {
            if let Ok(val) = serde_yaml::from_str::<serde_json::Value>(&config_content) {
                if let Some(author) = val.get("author").and_then(|a| a.as_str()) {
                    author_name = author.to_string();
                }
            }
        }
    }

    // 写入书名和作者
    full_text.push_str(&format!("《{}》\n", book_title));
    if !author_name.is_empty() {
        full_text.push_str(&format!("作者：{}\n", author_name));
    }
    full_text.push_str("\n\n");

    let mut global_chapter_index = 1;

    for vol in outline.volumes {
        let mut volume_text = String::new();
        let mut has_written_chapters = false;

        for cap in vol.children {
            // 读取实际文件
            let chapter_filename = format!("{}.md", cap.title.replace("/", "_").replace("\\", "_"));
            let path = Path::new(&project_path)
                .join("chapters")
                .join(&vol.title)
                .join(&chapter_filename);

            if path.exists() {
                if let Ok(content) = fs::read_to_string(path) {
                    has_written_chapters = true;
                    volume_text.push_str(&format!("第{}章 {}\n\n", global_chapter_index, cap.title));
                    global_chapter_index += 1;

                    // 移除文件开头可能存在的 # 标题行
                    let lines: Vec<&str> = content.lines().collect();
                    let mut content_body = String::new();
                    let mut skipped_title = false;

                    for line in lines {
                        let trimmed = line.trim();
                        if !skipped_title && trimmed.starts_with('#') {
                            skipped_title = true;
                            continue;
                        }
                        if skipped_title && content_body.is_empty() && trimmed.is_empty() {
                            continue;
                        }
                        content_body.push_str(line);
                        content_body.push('\n');
                    }

                    volume_text.push_str(content_body.trim());
                    volume_text.push_str("\n\n");
                }
            }
        }

        // 只有当卷下有已写章节时，才添加卷标题和章节内容
        if has_written_chapters {
            full_text.push_str(&format!("【{}】\n\n", vol.title));
            full_text.push_str(&volume_text);
        }
    }

    match std::fs::write(&target_file_path, &full_text) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("导出成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("保存文件失败: {}", e)),
        }),
    }
}

/// 接收来自前端的请求，调用 OpenAI 兼容的 /models 接口获取模型列表
#[tauri::command]
pub async fn fetch_models(endpoint: String, api_key: String) -> Result<FetchModelsResult, String> {
    let mut api_endpoint = endpoint.trim_end_matches('/').to_string();

    // 移除可能存在的 /chat/completions 后缀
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

/// 加载或初始化本地小说项目
#[tauri::command]
pub async fn load_project(path: String) -> Result<LoadProjectResult, String> {
    let project_path = Path::new(&path);

    // 如果路径不存在，尝试创建它
    if !project_path.exists() {
        if let Err(e) = std::fs::create_dir_all(project_path) {
            return Ok(LoadProjectResult {
                success: false,
                name: String::new(),
                path: String::new(),
                error: Some(format!("创建项目目录失败: {}", e)),
                book_title: None,
            });
        }
    } else if !project_path.is_dir() {
        return Ok(LoadProjectResult {
            success: false,
            name: String::new(),
            path: String::new(),
            error: Some("指定路径已存在但不是一个有效的目录".to_string()),
            book_title: None,
        });
    }

    // 验证或初始化核心目录结构
    let required_dirs = ["chapters", "knowledge", "config", "summaries", "reviews"];

    for dir in required_dirs {
        let dir_path = project_path.join(dir);
        if !dir_path.exists() {
            if let Err(e) = std::fs::create_dir(&dir_path) {
                return Ok(LoadProjectResult {
                    success: false,
                    name: String::new(),
                    path: String::new(),
                    error: Some(format!("初始化子目录 {} 失败: {}", dir, e)),
                    book_title: None,
                });
            }
        } else if !dir_path.is_dir() {
            return Ok(LoadProjectResult {
                success: false,
                name: String::new(),
                path: String::new(),
                error: Some(format!("路径 {} 已存在但并不是目录", dir)),
                book_title: None,
            });
        }
    }

    // 初始化默认的 config.yaml 如果不存在
    let config_file = project_path.join("config").join("config.yaml");
    if !config_file.exists() {
        let default_config = r#"
project_name: "新小说"
author: ""
version: "2.0"
LLM:
  provider: "openai"
  model: "gpt-4o"
"#;
        let _ = std::fs::write(&config_file, default_config.trim());
    }

    // 初始化 summaries.yaml 如果不存在
    let summaries_file = project_path.join("summaries").join("summaries.yaml");
    if !summaries_file.exists() {
        let default_summaries = "summaries: []\n";
        let _ = std::fs::write(&summaries_file, default_summaries);
    }

    let name = project_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    // 尝试从 outline.yaml 获取书名
    let mut book_title = None;
    let outline_path = project_path.join("outline.yaml");
    if outline_path.exists() {
        if let Ok(content) = std::fs::read_to_string(&outline_path) {
            if let Ok(val) = serde_yaml::from_str::<serde_json::Value>(&content) {
                if let Some(title) = val.get("title").and_then(|t| t.as_str()) {
                    book_title = Some(title.to_string());
                }
            }
        }
    }

    Ok(LoadProjectResult {
        success: true,
        name,
        path: path.clone(),
        error: None,
        book_title,
    })
}

#[derive(Serialize, Deserialize, Debug)]
pub struct GenericResult {
    pub success: bool,
    pub data: Option<String>,
    pub error: Option<String>,
}

// =====================================================================
//  写作进度统计 (Writing Statistics)
// =====================================================================

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DailyStat {
    pub date: String,
    pub word_count: u32,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct WritingHistory {
    pub history: Vec<DailyStat>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct VolumeStat {
    pub name: String,
    pub completed_chapters: u32,
    pub total_chapters: u32,
    pub word_count: u32,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct WritingStats {
    pub total_words: u32,
    pub total_chapters_completed: u32,
    pub total_chapters_planned: u32,
    pub target_words: u32,
    pub daily_history: Vec<DailyStat>,
    pub volume_stats: Vec<VolumeStat>,
}

fn get_word_count(content: &str) -> u32 {
    // 粗略统计非空白字符
    content.chars().filter(|c| !c.is_whitespace()).count() as u32
}

fn get_history_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path).join("stats").join("history.json")
}

fn read_history(project_path: &str) -> WritingHistory {
    let path = get_history_file(project_path);
    if let Ok(content) = fs::read_to_string(path) {
        serde_json::from_str(&content).unwrap_or_default()
    } else {
        WritingHistory::default()
    }
}

fn save_history(project_path: &str, history: &WritingHistory) -> Result<(), String> {
    let path = get_history_file(project_path);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let content = serde_json::to_string_pretty(history)
        .map_err(|e| format!("序列化历史记录失败: {}", e))?;
    fs::write(path, content).map_err(|e| format!("写入历史记录失败: {}", e))?;
    Ok(())
}

#[tauri::command]
pub async fn sync_writing_history(project_path: String) -> Result<GenericResult, String> {
    let stats = match get_writing_stats(project_path.clone()).await {
        Ok(s) => s,
        Err(e) => return Ok(GenericResult { success: false, data: None, error: Some(e) }),
    };

    let mut history = read_history(&project_path);
    let today = Local::now().format("%Y-%m-%d").to_string();

    // 如果今天已记录，更新它，否则新增
    if let Some(entry) = history.history.iter_mut().find(|h| h.date == today) {
        entry.word_count = stats.total_words;
    } else {
        history.history.push(DailyStat { date: today, word_count: stats.total_words });
    }

    // 只保留最近 30 天的历史
    if history.history.len() > 30 {
        history.history.remove(0);
    }

    save_history(&project_path, &history)?;

    Ok(GenericResult { success: true, data: Some("同步成功".to_string()), error: None })
}

#[tauri::command]
pub async fn get_writing_stats(project_path: String) -> Result<WritingStats, String> {
    let mut total_words = 0;
    let mut total_chapters_completed = 0;
    let mut total_chapters_planned = 0;
    let mut volume_stats = Vec::new();

    // 1. 加载大纲获取计划
    let outline_path = Path::new(&project_path).join("outline.yaml");
    let outline_data: Option<OutlineData> = if outline_path.exists() {
        let content = fs::read_to_string(&outline_path).map_err(|e| e.to_string())?;
        serde_yaml::from_str(&content).ok()
    } else {
        None
    };

    let target_words = 500000; // 默认目标

    // 2. 扫描章节获取实际进度
    if let Some(data) = outline_data {
        total_chapters_planned = data.total_target_chapters;
        
        for vol in data.volumes {
            let mut vol_words = 0;
            let mut vol_completed = 0;
            let mut vol_total = 0;

            if let Some(children) = Some(&vol.children) {
                vol_total = children.len() as u32;
                for ch in children {
                    // 读取实际文件统计字数
                    let chapter_filename = format!("{}.md", ch.title.replace("/", "_").replace("\\", "_"));
                    let path = Path::new(&project_path)
                        .join("chapters")
                        .join(&vol.title)
                        .join(&chapter_filename);
                    
                    if let Ok(content) = fs::read_to_string(path) {
                        let count = get_word_count(&content);
                        vol_words += count;
                        total_words += count;
                        
                        // 只要文件存在且能读取，就判定为已完成（符合用户“保存即完成”的逻辑）
                        vol_completed += 1;
                        total_chapters_completed += 1;
                    }
                }
            }

            volume_stats.push(VolumeStat {
                name: vol.title,
                completed_chapters: vol_completed,
                total_chapters: vol_total,
                word_count: vol_words,
            });
        }
    }

    // 3. 读取历史
    let history = read_history(&project_path);

    Ok(WritingStats {
        total_words,
        total_chapters_completed,
        total_chapters_planned: total_chapters_planned as u32,
        target_words,
        daily_history: history.history,
        volume_stats,
    })
}

/// 章节信息条目
#[derive(Serialize, Deserialize, Debug)]
pub struct ChapterEntry {
    pub filename: String,
    pub title: String,
    pub volume: String,
}

/// 读取项目配置文件 (YAML)
#[tauri::command]
pub async fn read_config(project_path: String) -> Result<GenericResult, String> {
    let config_path = Path::new(&project_path).join("config").join("config.yaml");

    if !config_path.exists() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("找不到 config/config.yaml 配置文件".to_string()),
        });
    }

    match std::fs::read_to_string(&config_path) {
        Ok(content) => Ok(GenericResult {
            success: true,
            data: Some(content),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("读取配置失败: {}", e)),
        }),
    }
}

/// 保存配置文件 (YAML 字符串直接写入)
#[tauri::command]
pub async fn save_config(project_path: String, content: String) -> Result<GenericResult, String> {
    let config_dir = Path::new(&project_path).join("config");
    // 确保 config 目录存在
    if !config_dir.exists() {
        let _ = std::fs::create_dir_all(&config_dir);
    }

    let config_path = config_dir.join("config.yaml");

    match std::fs::write(&config_path, &content) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("配置保存成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("写入配置失败: {}", e)),
        }),
    }
}

/// 列出项目内所有章节文件
#[tauri::command]
pub async fn list_chapters(project_path: String) -> Result<Vec<ChapterEntry>, String> {
    let chapters_dir = Path::new(&project_path).join("chapters");
    let mut entries = Vec::new();

    if !chapters_dir.exists() {
        return Ok(entries);
    }

    // 遍历 chapters 目录下 volume_* 子目录
    if let Ok(volumes) = std::fs::read_dir(&chapters_dir) {
        for vol_entry in volumes.flatten() {
            let vol_path = vol_entry.path();
            if vol_path.is_dir() {
                let vol_name = vol_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();

                // 遍历卷目录内的 .md 文件
                if let Ok(chapters) = std::fs::read_dir(&vol_path) {
                    for ch_entry in chapters.flatten() {
                        let ch_path = ch_entry.path();
                        if ch_path.extension().map_or(false, |e| e == "md") {
                            let filename = ch_path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string();

                            // 尝试从文件读取第一行作为标题
                            let title = std::fs::read_to_string(&ch_path)
                                .ok()
                                .and_then(|c| {
                                    c.lines()
                                        .next()
                                        .map(|l| l.trim_start_matches('#').trim().to_string())
                                })
                                .unwrap_or_else(|| filename.replace(".md", ""));

                            entries.push(ChapterEntry {
                                filename,
                                title,
                                volume: vol_name.clone(),
                            });
                        }
                    }
                }
            }
        }
    }

    // 按卷和文件名排序
    entries.sort_by(|a, b| a.volume.cmp(&b.volume).then(a.filename.cmp(&b.filename)));

    Ok(entries)
}

/// 读取单个章节内容
#[tauri::command]
pub async fn read_chapter(
    project_path: String,
    volume: String,
    filename: String,
) -> Result<GenericResult, String> {
    let chapter_path = Path::new(&project_path)
        .join("chapters")
        .join(&volume)
        .join(&filename);

    match std::fs::read_to_string(&chapter_path) {
        Ok(content) => Ok(GenericResult {
            success: true,
            data: Some(content),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("读取章节失败: {}", e)),
        }),
    }
}

/// 保存章节内容
#[tauri::command]
pub async fn save_chapter(
    project_path: String,
    volume: String,
    filename: String,
    content: String,
) -> Result<GenericResult, String> {
    let chapter_dir = Path::new(&project_path).join("chapters").join(&volume);

    // 确保卷目录存在
    if !chapter_dir.exists() {
        let _ = std::fs::create_dir_all(&chapter_dir);
    }

    let chapter_path = chapter_dir.join(&filename);

    match std::fs::write(&chapter_path, &content) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("章节保存成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("保存章节失败: {}", e)),
        }),
    }
}

/// 聊天消息结构
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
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

// =====================================================================
//  知识库管理命令 (Knowledge Base CRUD)
// =====================================================================

/// 知识库条目结构 — 与 Python 的 KnowledgeEntry 对齐
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct KnowledgeEntryData {
    pub id: String,
    pub category: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub attributes: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub first_appearance: String,
    #[serde(default)]
    pub last_updated: String,
    #[serde(default)]
    pub related_entries: Vec<String>,
}

/// 知识库 YAML 文件顶层结构 (与 Python _save_to_disk / _load_from_disk 兼容)
#[derive(Serialize, Deserialize, Debug)]
struct KnowledgeFileWrapper {
    entries: Vec<KnowledgeEntryData>,
}

/// 从磁盘读取项目全部知识库条目
fn read_all_knowledge_entries(project_path: &str) -> Vec<KnowledgeEntryData> {
    let kb_dir = Path::new(project_path).join("knowledge");
    let mut all_entries = Vec::new();

    if !kb_dir.exists() {
        return all_entries;
    }

    if let Ok(dir_entries) = std::fs::read_dir(&kb_dir) {
        for entry in dir_entries.flatten() {
            let path = entry.path();
            if path.extension().map_or(false, |e| e == "yaml" || e == "yml") {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(wrapper) = serde_yaml::from_str::<KnowledgeFileWrapper>(&content) {
                        all_entries.extend(wrapper.entries);
                    }
                }
            }
        }
    }

    all_entries
}

/// 将条目按类别分组后写回磁盘
fn write_knowledge_entries(project_path: &str, entries: &[KnowledgeEntryData]) -> Result<(), String> {
    let kb_dir = Path::new(project_path).join("knowledge");
    std::fs::create_dir_all(&kb_dir).map_err(|e| format!("创建知识库目录失败: {}", e))?;

    // 按类别分组
    let mut by_category: HashMap<String, Vec<&KnowledgeEntryData>> = HashMap::new();
    for entry in entries {
        by_category
            .entry(entry.category.clone())
            .or_default()
            .push(entry);
    }

    // 清除旧的类别文件（找出磁盘上存在但分组后已空的类别）
    if let Ok(dir_entries) = std::fs::read_dir(&kb_dir) {
        for dir_entry in dir_entries.flatten() {
            let path = dir_entry.path();
            if path.extension().map_or(false, |e| e == "yaml" || e == "yml") {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                // 例如 characters.yaml → category = character (去掉结尾 s)
                let cat = stem.trim_end_matches('s').to_string();
                if !by_category.contains_key(&cat) {
                    // 该类别已没有条目，写一个空列表
                    let wrapper = KnowledgeFileWrapper { entries: vec![] };
                    if let Ok(yaml_str) = serde_yaml::to_string(&wrapper) {
                        let _ = std::fs::write(&path, yaml_str);
                    }
                }
            }
        }
    }

    // 写入每个类别的 YAML 文件
    for (category, cat_entries) in &by_category {
        let filename = format!("{}s.yaml", category); // character → characters.yaml
        let file_path = kb_dir.join(&filename);
        let owned: Vec<KnowledgeEntryData> = cat_entries.iter().map(|e| (*e).clone()).collect();
        let wrapper = KnowledgeFileWrapper { entries: owned };
        let yaml_str = serde_yaml::to_string(&wrapper)
            .map_err(|e| format!("序列化知识库条目失败: {}", e))?;
        std::fs::write(&file_path, yaml_str)
            .map_err(|e| format!("写入 {} 失败: {}", filename, e))?;
    }

    Ok(())
}

/// 列出项目知识库所有条目 (可选 category 过滤)
#[tauri::command]
pub async fn list_knowledge_entries(
    project_path: String,
    category: Option<String>,
) -> Result<Vec<KnowledgeEntryData>, String> {
    let mut entries = read_all_knowledge_entries(&project_path);

    if let Some(cat) = category {
        entries.retain(|e| e.category == cat);
    }

    // 按名称排序
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// 根据大纲(按卷)精炼知识库：扫描选用的大纲卷，对比现有知识库，新增缺失项
#[tauri::command]
pub async fn refine_knowledge_from_outline(
    app: tauri::AppHandle,
    project_path: String,
    volume_ids: Vec<String>,
    endpoint: String,
    api_key: String,
    model: String,
) -> Result<GenericResult, String> {
    // 1. 获取现有大纲并提取指定卷的内容
    let outline_res = load_outline(project_path.clone()).await;
    let outline_json_str = outline_res.map_err(|e| format!("加载大纲失败: {}", e))?.data.unwrap_or_default();
    
    let outline_data: OutlineData = serde_json::from_str(&outline_json_str)
        .map_err(|e| format!("解析大纲失败: {}", e))?;

    let mut selected_outline_text = String::new();
    for vol in outline_data.volumes {
        if volume_ids.contains(&vol.id) {
            selected_outline_text.push_str(&format!("【卷名】：{}\n", vol.title));
            selected_outline_text.push_str(&format!("卷简介：{}\n", vol.summary));
            for cap in vol.children {
                selected_outline_text.push_str(&format!("  - 第{}章: {} (摘要: {})\n", cap.id, cap.title, cap.summary));
            }
            selected_outline_text.push_str("\n");
        }
    }

    if selected_outline_text.is_empty() {
        return Ok(GenericResult { success: false, data: None, error: Some("未找到选定的卷内容".to_string()) });
    }

    // 2. 获取当前知识库内容
    let current_kb = list_knowledge_entries(project_path.clone(), None).await?;
    let mut existing_names = Vec::new();
    let mut existing_kb_text = String::new();
    for entry in &current_kb {
        existing_names.push(entry.name.clone());
        existing_kb_text.push_str(&format!("- [{}] {}\n", entry.category, entry.name));
    }

    let categories = ["character", "faction", "location", "item"];
    let mut added_count = 0;

    // 统一定义需要 JSON 序列化的返回格式，不需要 id 因为是新增条目
    #[derive(Deserialize, Debug)]
    struct ExtractedEntry {
        pub name: String,
        pub description: String,
        #[serde(default)]
        pub attributes: std::collections::HashMap<String, String>,
        #[serde(default)]
        pub first_appearance: String,
    }

    #[derive(Deserialize, Debug)]
    struct ExtractedEntries {
        entries: Vec<ExtractedEntry>,
    }

    // 分批次调用 AI 进行精炼（分角色、势力、地点、物品等），避免单次输出过长
    for cat in categories {
        let cat_label = match cat {
            "character" => "角色",
            "faction" => "势力",
            "location" => "地点",
            "item" => "物品",
            _ => cat,
        };

        let _ = app.emit("kb-refine-progress", format!("正在分析大纲中的【{}】设定...", cat_label));

        let prompt = format!(
            r#"你是专业的小说世界观架构师。请阅读以下由于大纲更新产生的内容，并对比现有知识库条目。
任务：提取大纲中出现，但**尚未存在**于当前知识库中的【{}】实体，为它们生成详细设定。

如果该实体已经在下方「现有知识库条目」列表中，**请略过不要生成**。

【大纲内容（涉及的卷）】：
{}

【现有知识库条目（跳过这些）】：
{}

请返回一个严格的 JSON 对象，包含一个 "entries" 数组。数组中每个对象必须符合以下格式（空数组则代表没有新增）：
{{
  "category": "{}",
  "name": "实体名称",
  "description": "详细设定描述",
  "attributes": {{"重要度": "主线/支线", "特长": "..."}},
  "first_appearance": "首登场大致章节或卷"
}}
"#,
            cat_label, selected_outline_text, existing_kb_text, cat
        );

        let mut current_messages = vec![
            serde_json::json!({"role": "system", "content": "你只输出合法的 JSON，不要输出任何 markdown 代码块格式标记(如 ```json)或其他文字。"}),
            serde_json::json!({"role": "user", "content": prompt.clone()})
        ];

        let mut retry_count = 0;
        let max_retries = 3;

        while retry_count < max_retries {
            if retry_count > 0 {
                let _ = app.emit("kb-refine-progress", format!("【{}】遇到格式错误，正在让大模型尝试第 {} 次自动修复...", cat_label, retry_count));
            }

            let mut api_url = endpoint.trim_end_matches('/').to_string();
            if !api_url.ends_with("/chat/completions") {
                api_url = format!("{}/chat/completions", api_url.strip_suffix("/chat").unwrap_or(&api_url));
            }

            let body = serde_json::json!({
                "model": model,
                "messages": current_messages,
                "temperature": 0.4,
                "response_format": { "type": "json_object" },
                "stream": true
            });

            let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(120)).build().unwrap_or_default();
            println!("Sending API request to: {}", api_url);
            
            let response = match client.post(&api_url).header("Authorization", format!("Bearer {}", api_key)).json(&body).send().await {
                Ok(r) => r,
                Err(e) => {
                    let err_msg = format!("请求 {} 失败: {}", api_url, e);
                    eprintln!("{}", err_msg);
                    let _ = app.emit("kb-refine-progress", err_msg);
                    retry_count += 1;
                    continue;
                }
            };

            let status = response.status();
            if !status.is_success() {
                let err_msg = format!("API 失败 ({}): {}", status, response.text().await.unwrap_or_default());
                eprintln!("{}", err_msg);
                let _ = app.emit("kb-refine-progress", err_msg);
                retry_count += 1;
                continue;
            }

            use futures_util::StreamExt;
            let mut stream = response.bytes_stream();
            let mut accumulated_content = String::new();
            let mut line_buf = String::new();

            while let Some(chunk_result) = stream.next().await {
                match chunk_result {
                    Ok(chunk) => {
                        let text = String::from_utf8_lossy(&chunk);
                        line_buf.push_str(&text);

                        while let Some(pos) = line_buf.find('\n') {
                            let line = line_buf[..pos].trim().to_string();
                            line_buf = line_buf[pos + 1..].to_string();

                            if line.starts_with("data: ") {
                                let data = &line[6..];
                                if data == "[DONE]" { break; }

                                if let Ok(json) = serde_json::from_str::<serde_json::Value>(data) {
                                    if let Some(delta) = json.get("choices").and_then(|c| c.get(0)).and_then(|c| c.get("delta")) {
                                        if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                            accumulated_content.push_str(content);
                                            if accumulated_content.len() % 50 < 5 {
                                                 let _ = app.emit("kb-refine-progress", format!("正在从 AI 获取【{}】数据...已接收 {} 字符", cat_label, accumulated_content.len()));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    Err(e) => {
                        let err_msg = format!("流读取中断: {}", e);
                        let _ = app.emit("kb-refine-progress", err_msg);
                        break;
                    }
                }
            }

            let clean_content = accumulated_content.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
            println!("Cleaned JSON content for {}: {}", cat, clean_content);
            
            match serde_json::from_str::<ExtractedEntries>(clean_content) {
                Ok(parsed) => {
                    for entry in parsed.entries {
                        if !existing_names.contains(&entry.name) {
                            println!("Adding new entry: {}", entry.name);
                            
                            let attributes_value: HashMap<String, serde_json::Value> = entry
                                .attributes
                                .iter()
                                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                                .collect();

                            let _ = add_knowledge_entry(
                                project_path.clone(),
                                cat.to_string(),
                                entry.name.clone(),
                                entry.description.clone(),
                                Some(attributes_value),
                                Some(entry.first_appearance.clone()),
                            ).await;
                            existing_names.push(entry.name.clone());
                            added_count += 1;
                        }
                    }
                    // 解析并保存成功，跳出重试循环
                    break; 
                },
                Err(e) => {
                    let err_msg = format!("解析【{}】返回的 JSON 失败: {}", cat_label, e);
                    eprintln!("{}\nContent:\n{}", err_msg, clean_content);
                    
                    if retry_count == max_retries - 1 {
                        // 最后一次重试还是失败
                        let _ = app.emit("kb-refine-progress", format!("【{}】解析彻底失败: {}", cat_label, e));
                    } else {
                        // 准备下一次重试：把错误信息和残缺输出告知模型
                        current_messages.push(serde_json::json!({"role": "assistant", "content": clean_content}));
                        current_messages.push(serde_json::json!({
                            "role": "user", 
                            "content": format!("你刚才输出的 JSON 存在格式错误无法解析，导致程序崩溃了。错误原因是：`{}`。这通常是因为你输出截断或漏掉了闭合括号/必填字段。请**立即修正之前的语法错误**，并**重新完整地输出一遍合法的 JSON**，严格只输出 JSON，不要任何其他解释文字。", e)
                        }));
                    }
                }
            }
            retry_count += 1;
        }
    }

    let _ = app.emit("kb-refine-progress", "分析完成！".to_string());

    Ok(GenericResult {
        success: true,
        data: Some(format!("成功从选定大纲卷中提取并入库了 {} 个新实体设定。", added_count)),
        error: None,
    })
}

#[derive(Deserialize, Debug)]
struct ExtractedEntry {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub attributes: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub first_appearance: String,
}

#[derive(Deserialize, Debug)]
struct StatusUpdate {
    pub target_name: String,
    pub update_summary: String,
}

#[derive(Deserialize, Debug)]
struct ChapterKnowledgeExtraction {
    pub new_entries: Vec<ExtractedEntry>,
    pub status_updates: Vec<StatusUpdate>,
}

/// 从章节正文中自动提取知识点并更新知识库
#[tauri::command]
pub async fn extract_knowledge_from_chapter(
    app: tauri::AppHandle,
    project_path: String,
    content: String,
    volume_title: String,
    chapter_title: String,
    endpoint: String,
    api_key: String,
    model: String,
) -> Result<GenericResult, String> {
    let _ = app.emit("kb-extract-progress", "开始分析章节正文以提取设定变化...".to_string());

    // 1. 准备上下文：读取现有知识库条目名称，避免重复
    let mut entries = read_all_knowledge_entries(&project_path);
    let existing_names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    let existing_kb_text = entries.iter()
        .take(100) // 限制上下文长度
        .map(|e| format!("{}({}): {}", e.name, e.category, e.description))
        .collect::<Vec<_>>()
        .join("\n");

    // 2. 构造 Prompt
    let prompt = format!(
        r#"你是一个专业的小说设定分析专家。请精读以下最新的章节正文。
当前位置：【{} - {}】

任务：
1. 识别文中新出现的【角色、势力、地点、物品、体系、历史事件】等，生成详细设定。
2. 识别文中已有实体的**重大状态变化**（特别是角色死亡、重伤、地位剧变、关系破裂等）。

【章节正文】：
---
{}
---

【现有知识库概览】：
{}

在得出最终结论前，你必须遵循以下步骤：
1. 先使用 `think_out_loud` 工具分析正文中的新增点和变化点，并计划你需要查阅哪些现有设定。
2. 使用 `search_knowledge` 工具去查询你不确定的实体是否已经在库中。例如看到“沈听澜吐血”，先查查沈听澜以前写没写过。
3. 查阅完毕后，如果你需要结束并提交提取的数据，必须输出一个严格的 JSON 对象。

最终输出 JSON 格式要求：
包含两个数组：
- "new_entries": [] 数组，每个对象包含 category (如 character, faction, location, item, worldview_elements), name, description, attributes(Map), first_appearance。
- "status_updates": [] 数组，每个对象包含 target_name (原有实体的精确名称), update_summary (描述发生了什么变化，必须注明发生在【{}】)。

只输出 JSON，严禁带 markdown 代码块符号，不要混入任何解释。
"#,
        volume_title, chapter_title, content, existing_kb_text, format!("{} {}", volume_title, chapter_title)
    );

    let tools = serde_json::json!([
        {
            "type": "function",
            "function": {
                "name": "think_out_loud",
                "description": "输出你的分析及查字典计划。此工具让你有空间先行思考而不干扰最终的纯 JSON。提交分析后，系统会记录，你可以继续调用其他工具或输出最终 JSON。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "thought": { "type": "string", "description": "内部思考与核实计划" }
                    },
                    "required": ["thought"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_knowledge",
                "description": "查阅现有的知识库，确认某个人物或势力是否已经是老设定了。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "关键词（人名、地名等）" },
                        "category": { "type": "string", "description": "限定分类（可选：characters, factions等）" }
                    },
                    "required": ["query"]
                }
            }
        }
    ]);

    // 3. 调用 LLM (Agent Loop)
    let mut messages = vec![
        serde_json::json!({"role": "system", "content": "你是一个专业的小说设定分析助理。你负责从正文中提取关键设定、人物动态和世界观细节。\n为了保证数据的严谨性，你必须遵守以下流程：\n1. **前置思考**：首先调用 think_out_loud 记录你的分析思路，特别是需要核实哪些老设定。\n2. **核实库存**：使用 search_knowledge 检索知识库，避免重复创建已有的条目或产生冲突。\n3. **精准提取**：最后根据核实结果，输出严格符合 JSON 结构的提取报告。\n请保持极高的专业度，不要放过任何细微的设定变动。"}),
        serde_json::json!({"role": "user", "content": prompt})
    ];

    let mut api_url = endpoint.trim_end_matches('/').to_string();
    if !api_url.ends_with("/chat/completions") {
        api_url = format!("{}/chat/completions", api_url.strip_suffix("/chat").unwrap_or(&api_url));
    }

    let mut final_json_text = String::new();
    let max_rounds = 5;
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(120)).build().unwrap_or_default();

    for _round in 0..max_rounds {
        let body = serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "temperature": 0.3,
            "response_format": { "type": "json_object" },
            "max_tokens": 3000,
            "stream": true
        });

        let response = match client.post(&api_url).header("Authorization", format!("Bearer {}", api_key)).json(&body).send().await {
            Ok(r) => r,
            Err(e) => return Err(format!("API请求失败: {}", e)),
        };

        if !response.status().is_success() {
            return Err(format!("API返回错误: {}", response.status()));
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
                                    }
                                    if let Some(content) = delta.get("content").and_then(|c| c.as_str()) {
                                        full_content.push_str(content);
                                    }
                                    if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
                                        for tc in tcs {
                                            let index = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                                            let entry = tool_calls_map.entry(index).or_insert_with(ToolCallTracker::default);
                                            if let Some(id) = tc.get("id").and_then(|i| i.as_str()) { if entry.id.is_empty() { entry.id = id.to_string(); } }
                                            if let Some(func) = tc.get("function") {
                                                if let Some(name) = func.get("name").and_then(|n| n.as_str()) { if entry.name.is_empty() { entry.name = name.to_string(); } }
                                                if let Some(args) = func.get("arguments").and_then(|a| a.as_str()) { entry.arguments.push_str(args); }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => return Err(format!("流中断: {}", e)),
            }
        }

        if tool_calls_map.is_empty() {
            // 没有生成工具调用，这意味着 AI 返回了最终的 JSON
            final_json_text = full_content;
            break;
        } else {
            // 执行工具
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
                
                let result = match t.name.as_str() {
                    "think_out_loud" => {
                        let thought = args.get("thought").and_then(|t| t.as_str()).unwrap_or("...");
                        let _ = app.emit("kb-extract-progress", format!("🧠 AI 分析：{}", thought));
                        "思路已记录，请继续执行计划或输出提取结果的 JSON".to_string()
                    },
                    "search_knowledge" => {
                        let query = args.get("query").and_then(|q| q.as_str()).unwrap_or("未知");
                        let _ = app.emit("kb-extract-progress", format!("🔍 正在核对老知识库档案：{}...", query));
                        let cat = args.get("category").and_then(|c| c.as_str()).map(|c| c.to_string());
                        match search_knowledge(project_path.clone(), query.to_string(), cat).await {
                            Ok(res) => serde_json::to_string(&res).unwrap_or_else(|_| "[]".to_string()),
                            Err(e) => format!("Error: {}", e)
                        }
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

    let clean_json = final_json_text.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
    
    let extraction: ChapterKnowledgeExtraction = serde_json::from_str(clean_json)
        .map_err(|e| format!("解析 AI 提取结果失败: {}\n内容: {}", e, clean_json))?;

    let mut updated_count = 0;
    
    // 4. 处理新条目
    for entry in extraction.new_entries {
        if !existing_names.contains(&entry.name) {
            let attributes_value: HashMap<String, serde_json::Value> = entry.attributes
                .iter()
                .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                .collect();

            let _ = add_knowledge_entry(
                project_path.clone(),
                entry.category.clone(),
                entry.name.clone(),
                entry.description.clone(),
                Some(attributes_value),
                Some(entry.first_appearance.clone()),
            ).await;
            updated_count += 1;
        }
    }

    // 5. 处理状态更新
    // 重新读取以防刚才新增了
    entries = read_all_knowledge_entries(&project_path);
    let mut kb_changed = false;

    for update in extraction.status_updates {
        if let Some(target) = entries.iter_mut().find(|e| e.name == update.target_name) {
            target.description.push_str(&format!("\n\n【状态变更/重要事件】{}", update.update_summary));
            target.last_updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
            kb_changed = true;
            updated_count += 1;
        }
    }

    if kb_changed {
        write_knowledge_entries(&project_path, &entries)?;
    }

    let _ = app.emit("kb-extract-progress", "知识库更新完成！".to_string());

    Ok(GenericResult {
        success: true,
        data: Some(format!("分析完成：识别了 {} 处关键设定变化或新实体。", updated_count)),
        error: None,
    })
}

/// 搜索知识库条目 (名称 / 描述部分匹配)
#[tauri::command]
pub async fn search_knowledge(
    project_path: String,
    query: String,
    category: Option<String>,
) -> Result<Vec<KnowledgeEntryData>, String> {
    let entries = read_all_knowledge_entries(&project_path);
    let q = query.to_lowercase();

    let mut results: Vec<(i32, KnowledgeEntryData)> = Vec::new();

    for entry in entries {
        if let Some(ref cat) = category {
            if &entry.category != cat {
                continue;
            }
        }

        let name_lower = entry.name.to_lowercase();
        if name_lower == q {
            results.push((0, entry));
        } else if name_lower.starts_with(&q) {
            results.push((1, entry));
        } else if name_lower.contains(&q) {
            results.push((2, entry));
        } else if entry.description.to_lowercase().contains(&q) {
            results.push((3, entry));
        }
    }

    results.sort_by_key(|(p, _)| *p);
    Ok(results.into_iter().map(|(_, e)| e).collect())
}

/// 新增知识库条目
#[tauri::command]
pub async fn add_knowledge_entry(
    project_path: String,
    category: String,
    name: String,
    description: String,
    attributes: Option<HashMap<String, serde_json::Value>>,
    first_appearance: Option<String>,
) -> Result<KnowledgeEntryData, String> {
    let mut entries = read_all_knowledge_entries(&project_path);

    let new_entry = KnowledgeEntryData {
        id: Uuid::new_v4().to_string(),
        category,
        name,
        description,
        attributes: attributes.unwrap_or_default(),
        first_appearance: first_appearance.unwrap_or_default(),
        last_updated: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        related_entries: vec![],
    };

    entries.push(new_entry.clone());
    write_knowledge_entries(&project_path, &entries)?;

    Ok(new_entry)
}

/// 更新知识库条目
#[tauri::command]
pub async fn update_knowledge_entry(
    project_path: String,
    entry_id: String,
    name: Option<String>,
    description: Option<String>,
    category: Option<String>,
    attributes: Option<HashMap<String, serde_json::Value>>,
) -> Result<GenericResult, String> {
    let mut entries = read_all_knowledge_entries(&project_path);

    let found = entries.iter_mut().find(|e| e.id == entry_id);
    match found {
        Some(entry) => {
            if let Some(n) = name {
                entry.name = n;
            }
            if let Some(d) = description {
                entry.description = d;
            }
            if let Some(c) = category {
                entry.category = c;
            }
            if let Some(a) = attributes {
                entry.attributes = a;
            }
            entry.last_updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();

            write_knowledge_entries(&project_path, &entries)?;

            Ok(GenericResult {
                success: true,
                data: Some("条目已更新".to_string()),
                error: None,
            })
        }
        None => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("找不到 ID 为 {} 的知识库条目", entry_id)),
        }),
    }
}

/// 删除知识库条目
#[tauri::command]
pub async fn delete_knowledge_entry(
    project_path: String,
    entry_id: String,
) -> Result<GenericResult, String> {
    let mut entries = read_all_knowledge_entries(&project_path);
    let before_len = entries.len();
    entries.retain(|e| e.id != entry_id);

    if entries.len() == before_len {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("找不到 ID 为 {} 的知识库条目", entry_id)),
        });
    }

    write_knowledge_entries(&project_path, &entries)?;

    Ok(GenericResult {
        success: true,
        data: Some("条目已删除".to_string()),
        error: None,
    })
}

// =====================================================================
//  大纲管理命令 (Outline Management)
// =====================================================================

/// 大纲节点结构 (递归)
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct OutlineNodeData {
    pub id: String,
    pub level: i32,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub key_events: Vec<String>,
    #[serde(default)]
    pub characters_involved: Vec<String>,
    #[serde(default)]
    pub children: Vec<OutlineNodeData>,
}

/// 完整大纲
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct OutlineData {
    pub title: String,
    #[serde(default)]
    pub total_target_chapters: i32,
    #[serde(default)]
    pub volumes: Vec<OutlineNodeData>,
}

/// 加载项目大纲
#[tauri::command]
pub async fn load_outline(project_path: String) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    if !outline_path.exists() {
        return Ok(GenericResult {
            success: true,
            data: Some("null".to_string()),
            error: None,
        });
    }

    match std::fs::read_to_string(&outline_path) {
        Ok(content) => {
            // 验证 YAML 可解析后直接返回原始内容, 前端负责解析
            match serde_yaml::from_str::<serde_json::Value>(&content) {
                Ok(value) => {
                    let json_str = serde_json::to_string(&value).unwrap_or_default();
                    Ok(GenericResult {
                        success: true,
                        data: Some(json_str),
                        error: None,
                    })
                }
                Err(e) => Ok(GenericResult {
                    success: false,
                    data: None,
                    error: Some(format!("大纲 YAML 解析失败: {}", e)),
                }),
            }
        }
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("读取大纲文件失败: {}", e)),
        }),
    }
}

/// 保存项目大纲 (接收 JSON 字符串, 转为 YAML 写入磁盘)
#[tauri::command]
pub async fn save_outline(
    project_path: String,
    outline_json: String,
) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    // 解析 JSON → serde Value → 序列化为 YAML
    let value: serde_json::Value = serde_json::from_str(&outline_json)
        .map_err(|e| format!("大纲 JSON 解析失败: {}", e))?;

    let yaml_str =
        serde_yaml::to_string(&value).map_err(|e| format!("大纲 YAML 序列化失败: {}", e))?;

    match std::fs::write(&outline_path, &yaml_str) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("大纲保存成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("写入大纲文件失败: {}", e)),
        }),
    }
}

/// 更新大纲中的单个节点 (通过 ID 定位)
#[tauri::command]
pub async fn update_outline_node(
    project_path: String,
    node_id: String,
    title: Option<String>,
    summary: Option<String>,
    status: Option<String>,
    key_events: Option<Vec<String>>,
    characters_involved: Option<Vec<String>>,
) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    if !outline_path.exists() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("大纲文件不存在".to_string()),
        });
    }

    let content =
        std::fs::read_to_string(&outline_path).map_err(|e| format!("读取大纲失败: {}", e))?;

    let mut outline: OutlineData =
        serde_yaml::from_str(&content).map_err(|e| format!("解析大纲失败: {}", e))?;

    fn update_node_recursive(nodes: &mut Vec<OutlineNodeData>, id: &str, title: &Option<String>, summary: &Option<String>, status: &Option<String>, key_events: &Option<Vec<String>>, characters_involved: &Option<Vec<String>>) -> bool {
        for node in nodes.iter_mut() {
            if node.id == id {
                if let Some(t) = title { node.title = t.clone(); }
                if let Some(s) = summary { node.summary = s.clone(); }
                if let Some(st) = status { node.status = st.clone(); }
                if let Some(ke) = key_events { node.key_events = ke.clone(); }
                if let Some(ci) = characters_involved { node.characters_involved = ci.clone(); }
                return true;
            }
            if update_node_recursive(&mut node.children, id, title, summary, status, key_events, characters_involved) {
                return true;
            }
        }
        false
    }

    let found = update_node_recursive(
        &mut outline.volumes,
        &node_id,
        &title,
        &summary,
        &status,
        &key_events,
        &characters_involved,
    );

    if !found {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("未找到 ID 为 {} 的大纲节点", node_id)),
        });
    }

    let yaml_str =
        serde_yaml::to_string(&outline).map_err(|e| format!("序列化大纲失败: {}", e))?;

    std::fs::write(&outline_path, &yaml_str).map_err(|e| format!("写入大纲失败: {}", e))?;

    Ok(GenericResult {
        success: true,
        data: Some("大纲节点已更新".to_string()),
        error: None,
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChapterSummaryUpdate {
    pub chapter_id: String,
    pub summary: String,
    pub key_events: Option<Vec<String>>,
    pub characters_involved: Option<Vec<String>>,
}

/// 批量更新大纲中的章节摘要 (用于 Tier 2 批量生成)
#[tauri::command]
pub async fn batch_update_chapter_summaries(
    project_path: String,
    updates: Vec<ChapterSummaryUpdate>,
) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    if !outline_path.exists() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("大纲文件不存在".to_string()),
        });
    }

    let content =
        std::fs::read_to_string(&outline_path).map_err(|e| format!("读取大纲失败: {}", e))?;

    let mut outline: OutlineData =
        serde_yaml::from_str(&content).map_err(|e| format!("解析大纲失败: {}", e))?;

    // 辅助函数，对单个节点进行更新
    fn update_node_recursive(
        nodes: &mut Vec<OutlineNodeData>, 
        id: &str, 
        new_summary: &str,
        new_key_events: &Option<Vec<String>>,
        new_characters: &Option<Vec<String>>,
    ) -> bool {
        for node in nodes.iter_mut() {
            if node.id == id {
                node.summary = new_summary.to_string();
                if let Some(ke) = new_key_events {
                    node.key_events = ke.clone();
                }
                if let Some(ci) = new_characters {
                    node.characters_involved = ci.clone();
                }
                return true;
            }
            if update_node_recursive(&mut node.children, id, new_summary, new_key_events, new_characters) {
                return true;
            }
        }
        false
    }

    let mut updated_count = 0;
    for update in updates {
        if update_node_recursive(&mut outline.volumes, &update.chapter_id, &update.summary, &update.key_events, &update.characters_involved) {
            updated_count += 1;
        }
    }

    let yaml_str =
        serde_yaml::to_string(&outline).map_err(|e| format!("序列化大纲失败: {}", e))?;

    std::fs::write(&outline_path, &yaml_str).map_err(|e| format!("写入大纲失败: {}", e))?;

    Ok(GenericResult {
        success: true,
        data: Some(format!("批量更新了 {} 个节点", updated_count)),
        error: None,
    })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChapterTitleUpdate {
    pub chapter_id: String,
    pub title: String,
}

/// 批量更新大纲中的章节标题 (用于 Tier 2.5 批量命名)
#[tauri::command]
pub async fn batch_update_chapter_titles(
    project_path: String,
    updates: Vec<ChapterTitleUpdate>,
) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    if !outline_path.exists() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("大纲文件不存在".to_string()),
        });
    }

    let content =
        std::fs::read_to_string(&outline_path).map_err(|e| format!("读取大纲失败: {}", e))?;

    let mut outline: OutlineData =
        serde_yaml::from_str(&content).map_err(|e| format!("解析大纲失败: {}", e))?;

    fn update_title_recursive(nodes: &mut Vec<OutlineNodeData>, id: &str, new_title: &str) -> bool {
        for node in nodes.iter_mut() {
            if node.id == id {
                node.title = new_title.to_string();
                return true;
            }
            if update_title_recursive(&mut node.children, id, new_title) {
                return true;
            }
        }
        false
    }

    let mut updated_count = 0;
    for update in updates {
        if update_title_recursive(&mut outline.volumes, &update.chapter_id, &update.title) {
            updated_count += 1;
        }
    }

    let yaml_str =
        serde_yaml::to_string(&outline).map_err(|e| format!("序列化大纲失败: {}", e))?;

    std::fs::write(&outline_path, &yaml_str).map_err(|e| format!("写入大纲失败: {}", e))?;

    Ok(GenericResult {
        success: true,
        data: Some(format!("批量更新了 {} 个章节标题", updated_count)),
        error: None,
    })
}

/// 创建 AI 辅助生成的项目
#[tauri::command]
pub async fn create_ai_project(
    project_path: String,
    theme_json: String,
) -> Result<GenericResult, String> {
    // 1. 初始化空项目目录
    let load_res = load_project(project_path.clone()).await?;
    if !load_res.success {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("项目目录初始化失败: {:?}", load_res.error)),
        });
    }

    let project_dir = Path::new(&project_path);
    let theme_value: serde_json::Value = serde_json::from_str(&theme_json)
        .map_err(|e| format!("解析题材 JSON 失败: {}", e))?;

    // 2. 保存 config/theme.yaml
    let theme_yaml_str = serde_yaml::to_string(&theme_value)
        .map_err(|e| format!("序列化 theme.yaml 失败: {}", e))?;
    let theme_path = project_dir.join("config").join("theme.yaml");
    std::fs::write(&theme_path, &theme_yaml_str)
        .map_err(|e| format!("写入 theme.yaml 失败: {}", e))?;

    // 3. 构建大纲并保存 outline.yaml
    // 从 theme 提取 volumes，并加上默认的 title 和 total_target_chapters
    let mut outline_volumes = Vec::new();
    let mut global_chapter_index = 1;
    if let Some(volumes_arr) = theme_value.get("volumes").and_then(|v| v.as_array()) {
        for vol in volumes_arr {
            // 构造 OutlineNodeData
            let vol_title = vol.get("title").and_then(|t| t.as_str()).unwrap_or("新建卷").to_string();
            let vol_summary = vol.get("summary").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let vol_chapters = vol.get("chapter_count").and_then(|c| c.as_i64()).unwrap_or(20) as i32;
            
            let mut children = Vec::new();
            let mut current_vol_chapters_added = 0;
            
            // 首先尝试读取 AI 生成的具体章节
            if let Some(chapters_arr) = vol.get("chapters").and_then(|c| c.as_array()) {
                for ch in chapters_arr {
                    let ch_title = ch.get("title").and_then(|t| t.as_str()).unwrap_or(&format!("第{}章", global_chapter_index)).to_string();
                    let ch_summary = ch.get("summary").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    
                    let key_events = ch.get("key_events")
                        .and_then(|k| k.as_array())
                        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default();
                        
                    let characters_involved = ch.get("characters_involved")
                        .and_then(|k| k.as_array())
                        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(String::from)).collect())
                        .unwrap_or_default();

                    children.push(OutlineNodeData {
                        id: Uuid::new_v4().to_string(),
                        level: 2,
                        title: ch_title,
                        summary: ch_summary,
                        status: "not_started".to_string(),
                        key_events,
                        characters_involved,
                        children: vec![],
                    });
                    global_chapter_index += 1;
                    current_vol_chapters_added += 1;
                }
            }
            
            // 然后把该卷剩下的所需章节全部用空白章节补齐
            while current_vol_chapters_added < vol_chapters {
                children.push(OutlineNodeData {
                    id: Uuid::new_v4().to_string(),
                    level: 2,
                    title: format!("第{}章", global_chapter_index),
                    summary: "".to_string(),
                    status: "not_started".to_string(),
                    key_events: vec![],
                    characters_involved: vec![],
                    children: vec![],
                });
                global_chapter_index += 1;
                current_vol_chapters_added += 1;
            }

            let node = OutlineNodeData {
                id: Uuid::new_v4().to_string(),
                level: 1,
                title: vol_title,
                summary: vol_summary,
                status: "not_started".to_string(),
                key_events: vec![],
                characters_involved: vec![],
                children,
            };
            outline_volumes.push(node);
        }
    }

    let novel_title = theme_value.get("title").and_then(|t| t.as_str()).unwrap_or("AI 生成小说").to_string();
    let target_chapters = theme_value.get("target_chapters").and_then(|n| n.as_i64()).unwrap_or(100) as i32;

    let outline_data = OutlineData {
        title: novel_title.clone(),
        total_target_chapters: target_chapters,
        volumes: outline_volumes,
    };
    
    let outline_yaml_str = serde_yaml::to_string(&outline_data)
        .map_err(|e| format!("大纲序列化失败: {}", e))?;
    let outline_path = project_dir.join("outline.yaml");
    std::fs::write(&outline_path, &outline_yaml_str)
        .map_err(|e| format!("写入 outline.yaml 失败: {}", e))?;

    // 4. 将提前生成的各大设定块写入知识库
    let mut kb_entries = read_all_knowledge_entries(&project_path);
    
    let categories = vec![
        ("main_characters", "character"),
        ("main_relationships", "relationship"),
        ("main_factions", "faction"),
        ("system_rules", "system_rule"),
        ("key_locations", "location"),
        ("important_items", "item"),
        ("historical_events", "event"),
        ("worldview_elements", "world"),
    ];

    for (json_key, category) in categories {
        if let Some(arr) = theme_value.get(json_key).and_then(|c| c.as_array()) {
            for val in arr {
                let name = val.get("name").and_then(|n| n.as_str()).unwrap_or("未命名").to_string();
                let desc = val.get("description").and_then(|d| d.as_str()).unwrap_or("").to_string();
                
                let mut attrs = HashMap::new();
                if category == "character" {
                    let role = val.get("role").and_then(|r| r.as_str()).unwrap_or("").to_string();
                    let motivation = val.get("motivation").and_then(|m| m.as_str()).unwrap_or("").to_string();
                    if !role.is_empty() { attrs.insert("role".to_string(), serde_json::json!(role)); }
                    if !motivation.is_empty() { attrs.insert("motivation".to_string(), serde_json::json!(motivation)); }
                }

                let new_entry = KnowledgeEntryData {
                    id: Uuid::new_v4().to_string(),
                    category: category.to_string(),
                    name,
                    description: desc,
                    attributes: attrs,
                    first_appearance: "".to_string(),
                    last_updated: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                    related_entries: vec![],
                };
                kb_entries.push(new_entry);
            }
        }
    }
    
    let _ = write_knowledge_entries(&project_path, &kb_entries);

    Ok(GenericResult {
        success: true,
        data: Some("项目生成成功".to_string()),
        error: None,
    })
}

#[derive(Default, Debug, Clone)]
struct ToolCallTracker {
    id: String,
    name: String,
    arguments: String,
}

/// The main agent action loop for AI writing with tools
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
        } // stream end

        final_content.push_str(&full_content);

        if tool_calls_map.is_empty() {
            // 没有生成工具调用！直接完成
            let _ = app.emit("chat-done", "ok");
            return Ok(GenericResult { success: true, data: Some(final_content), error: None });
        } else {
            // 有工具调用，合并为 history message 并执行工具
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
                        format!("📚 正在查阅知识库「{}」—— 搜索关键词：{}", cat_label, query)
                    },
                    "get_outline" => "📋 正在通读整本小说大纲，掌握全局剧情脉络...".to_string(),
                    "list_chapters" => "📁 正在检索已完成的章节列表...".to_string(),
                    "read_chapter" => {
                        let vol = args.get("volume").and_then(|v| v.as_str()).unwrap_or("未知卷");
                        let fname = args.get("filename").and_then(|f| f.as_str()).unwrap_or("未知章节");
                        format!("📖 正在回顾前文：{} / {}", vol, fname.trim_end_matches(".md"))
                    },
                    "list_arc_summaries" => "📑 正在检索可用的弧摘要列表...".to_string(),
                    "read_arc_summary" => {
                        let fname = args.get("filename").and_then(|f| f.as_str()).unwrap_or("未知摘要");
                        format!("📝 正在阅读弧摘要：{}", fname.trim_end_matches(".md"))
                    },
                    "think_out_loud" => {
                        let thought = args.get("thought").and_then(|t| t.as_str()).unwrap_or("正在思考...");
                        format!("🧠 AI 思考中：{}", thought)
                    },
                    _ => format!("⚙️ 正在执行: {}", t.name)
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
                        match read_chapter(project_path.clone(), volume.clone(), filename.clone()).await {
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
                        // The thought has already been emitted to the frontend.
                        // We return a simple confirmation to the AI so it can proceed.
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
            // 进入下一轮！
        }
    }

    let _ = app.emit("chat-done", "Max rounds reached");
    Ok(GenericResult {
        success: true,
        data: Some(final_content),
        error: None,
    })
}

// ========================= Phase 14: 智能层级摘要 (Hierarchical Summaries) =========================

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TieredSummary {
    pub id: String,
    pub volume: String,
    pub tier: u8, // 1: 章级碎片 (5章), 2: 卷期提纲 (聚合T1), 3: 终极卷宗 (全卷)
    pub start_chapter: usize,
    pub end_chapter: usize,
    pub title: String,
    pub content: String,
    pub created_at: String,
    pub sub_summary_ids: Vec<String>, // 对于 T2/T3，这里记录它聚合了哪些下级 ID
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SummaryStore {
    pub summaries: Vec<TieredSummary>,
}

fn get_summaries_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path).join("summaries").join("summaries.yaml")
}

fn read_summary_store(project_path: &str) -> SummaryStore {
    let path = get_summaries_file(project_path);
    if let Ok(content) = std::fs::read_to_string(&path) {
        serde_yaml::from_str(&content).unwrap_or_default()
    } else {
        SummaryStore::default()
    }
}

fn write_summary_store(project_path: &str, store: &SummaryStore) -> Result<(), String> {
    let path = get_summaries_file(project_path);
    if let Some(parent) = path.parent() {
        if !parent.exists() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let yaml = serde_yaml::to_string(store).map_err(|e| format!("序列化失败: {}", e))?;
    std::fs::write(&path, yaml).map_err(|e| format!("写入摘要文件失败: {}", e))
}

/// 读取项目中所有摘要 (为了兼容前端旧接口和新树状 UI)
#[tauri::command]
pub async fn list_summaries(project_path: String) -> Result<Vec<TieredSummary>, String> {
    let path = get_summaries_file(&project_path);
    if !path.exists() {
        let parent = path.parent().unwrap();
        if !parent.exists() {
            let _ = std::fs::create_dir_all(parent);
        }
        let store = SummaryStore::default();
        let _ = write_summary_store(&project_path, &store);
    }
    let store = read_summary_store(&project_path);
    Ok(store.summaries)
}

/// 旧的 get_arc_summary 改为由前端直接在 list 中获取内容，或者专门留一个读取单篇功能
#[tauri::command]
pub async fn read_summary(project_path: String, summary_id: String) -> Result<GenericResult, String> {
    let store = read_summary_store(&project_path);
    if let Some(s) = store.summaries.iter().find(|s| s.id == summary_id) {
        Ok(GenericResult {
            success: true,
            data: Some(s.content.clone()),
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("摘要不存在".to_string()),
        })
    }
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

// ========================= Phase 16: 灵感辅助高级增强 (Inspiration Assistant Pro) =========================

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
