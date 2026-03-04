use std::path::Path;
use uuid::Uuid;
use std::collections::HashMap;

use super::common::GenericResult;
use super::outline::{OutlineData, OutlineNodeData};
use super::project::load_project;
use super::knowledge::{read_all_knowledge_entries, write_knowledge_entries, KnowledgeEntryData};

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