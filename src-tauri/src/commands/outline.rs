use serde::{Deserialize, Serialize};
use std::path::Path;

use super::common::GenericResult;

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
    pub custom_requirements: String,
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
    custom_requirements: Option<String>,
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

    fn update_node_recursive(nodes: &mut Vec<OutlineNodeData>, id: &str, title: &Option<String>, summary: &Option<String>, status: &Option<String>, key_events: &Option<Vec<String>>, characters_involved: &Option<Vec<String>>, custom_requirements: &Option<String>) -> bool {
        for node in nodes.iter_mut() {
            if node.id == id {
                if let Some(t) = title { node.title = t.clone(); }
                if let Some(s) = summary { node.summary = s.clone(); }
                if let Some(st) = status { node.status = st.clone(); }
                if let Some(ke) = key_events { node.key_events = ke.clone(); }
                if let Some(ci) = characters_involved { node.characters_involved = ci.clone(); }
                if let Some(cr) = custom_requirements { node.custom_requirements = cr.clone(); }
                return true;
            }
            if update_node_recursive(&mut node.children, id, title, summary, status, key_events, characters_involved, custom_requirements) {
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
        &custom_requirements,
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
    pub custom_requirements: Option<String>,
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
        new_custom_requirements: &Option<String>,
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
                if let Some(cr) = new_custom_requirements {
                    node.custom_requirements = cr.clone();
                }
                return true;
            }
            if update_node_recursive(&mut node.children, id, new_summary, new_key_events, new_characters, new_custom_requirements) {
                return true;
            }
        }
        false
    }

    let mut updated_count = 0;
    for update in updates {
        if update_node_recursive(&mut outline.volumes, &update.chapter_id, &update.summary, &update.key_events, &update.characters_involved, &update.custom_requirements) {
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
        data: Some(format!("批量更新了 {} 个节点标题", updated_count)),
        error: None,
    })
}