use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tauri::Emitter;
use uuid::Uuid;
use chrono::Local;

use super::common::GenericResult;
use super::outline::{load_outline, OutlineData};

/// 搜索知识库条目 (名称 / 描述部分匹配，按相关性排序)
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
pub fn read_all_knowledge_entries(project_path: &str) -> Vec<KnowledgeEntryData> {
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
pub fn write_knowledge_entries(project_path: &str, entries: &[KnowledgeEntryData]) -> Result<(), String> {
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
        pub attributes: HashMap<String, String>,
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
            "item" => "物品或功法",
            _ => cat,
        };

        let prompt = format!(
            "你是一个小说知识库整理专家。现在有一份大纲和已有的知识库目录，请提取大纲中出现的所有**新的**[{}]，生成完整的详细信息补充到知识库中。\n\n大纲内容:\n{}\n\n已有知识库目录:\n{}\n\n\n要求：\n1. 请仅提取并补充类别为 [{}] 的条目。\n2. 如果大纲中出现的项已经存在于知识库目录中，请忽略。\n3. 以严格的 JSON 格式输出，格式必须为 `{{ \"entries\": [ {{ \"name\": \"...\", \"description\": \"...\", \"attributes\": {{\"键\": \"值\"}}, \"first_appearance\": \"...\" }} ] }}`，请不要包含任何解释和其他文字，直接输出 JSON。",
            cat_label, selected_outline_text, existing_kb_text, cat
        );

        let mut api_url = endpoint.trim_end_matches('/').to_string();
        if !api_url.ends_with("/chat/completions") {
            api_url = format!("{}/chat/completions", api_url);
        }

        let body = serde_json::json!({
            "model": model,
            "messages": [
                {"role": "system", "content": "You must output a raw, valid JSON object, without any Markdown formatting, fences or backticks like ```json."},
                {"role": "user", "content": prompt}
            ],
            "temperature": 0.3,
            "max_tokens": 4096,
            "response_format": { "type": "json_object" }
        });

        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap();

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
                let _ = app.emit("chat-done", format!("提取[{}]失败: {}", cat_label, e));
                continue;
            }
        };

        if response.status().is_success() {
            if let Ok(json) = response.json::<serde_json::Value>().await {
                if let Some(content) = json
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("message"))
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_str())
                {
                    // 过滤可能带有的 ```json ``` 前后缀
                    let clean_content = content
                        .trim()
                        .trim_start_matches("```json")
                        .trim_end_matches("```")
                        .trim();

                    if let Ok(extracted) = serde_json::from_str::<ExtractedEntries>(clean_content) {
                        let mut all_entries = read_all_knowledge_entries(&project_path);
                        for new_entry in extracted.entries {
                            // 二次检查是否真的重名
                            if !existing_names.contains(&new_entry.name) {
                                // 转换 HashMap<String, String> 为 HashMap<String, Value>
                                let mut attrs = HashMap::new();
                                for (k, v) in new_entry.attributes {
                                    attrs.insert(k, serde_json::Value::String(v));
                                }

                                all_entries.push(KnowledgeEntryData {
                                    id: Uuid::new_v4().to_string(),
                                    category: cat.to_string(),
                                    name: new_entry.name.clone(),
                                    description: new_entry.description,
                                    attributes: attrs,
                                    first_appearance: new_entry.first_appearance,
                                    last_updated: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                                    related_entries: vec![],
                                });
                                existing_names.push(new_entry.name.clone());
                                added_count += 1;
                            }
                        }
                        // 写回全部条目
                        let _ = write_knowledge_entries(&project_path, &all_entries);
                    } else {
                        let _ = app.emit("chat-done", format!("解析[{}] JSON失败: {}", cat_label, clean_content));
                    }
                }
            }
        }
    }

    Ok(GenericResult {
        success: true,
        data: Some(format!("精炼完成，共新增了 {} 个知识库词条", added_count)),
        error: None,
    })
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

/// 提取章节知识库条目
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
    // 待实现
    let _app = app;
    let _project_path = project_path;
    let _content = content;
    let _volume_title = volume_title;
    let _chapter_title = chapter_title;
    let _endpoint = endpoint;
    let _api_key = api_key;
    let _model = model;
    Ok(GenericResult { success: true, data: None, error: None })
}

/// 删除知识库条目
#[tauri::command]
pub async fn delete_knowledge_entry(
    project_path: String,
    entry_id: String,
) -> Result<GenericResult, String> {
    let mut entries = read_all_knowledge_entries(&project_path);
    let original_len = entries.len();

    entries.retain(|e| e.id != entry_id);

    if entries.len() < original_len {
        write_knowledge_entries(&project_path, &entries)?;
        Ok(GenericResult {
            success: true,
            data: Some("删除成功".to_string()),
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到指定的知识库条目".to_string()),
        })
    }
}

/// 保存单条知识库记录 (新增或更新)
#[tauri::command]
pub async fn save_knowledge_entry(
    project_path: String,
    entry_json: String,
) -> Result<GenericResult, String> {
    let new_entry: KnowledgeEntryData = serde_json::from_str(&entry_json)
        .map_err(|e| format!("解析知识库条目失败: {}", e))?;

    let mut entries = read_all_knowledge_entries(&project_path);
    let mut updated = false;

    // 尝试更新现有条目
    for e in &mut entries {
        if e.id == new_entry.id {
            *e = new_entry.clone();
            updated = true;
            break;
        }
    }

    // 不存在则追加
    if !updated {
        entries.push(new_entry);
    }

    write_knowledge_entries(&project_path, &entries)?;

    Ok(GenericResult {
        success: true,
        data: Some("保存知识库成功".to_string()),
        error: None,
    })
}