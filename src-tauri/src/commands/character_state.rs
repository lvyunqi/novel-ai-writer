use chrono::Local;
use serde::{Deserialize, Serialize};
use std::path::Path;

use super::common::GenericResult;

/// 人物状态快照 — 记录角色在某个章节时间点的状态
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct CharacterStateSnapshot {
    pub character_id: String,
    pub character_name: String,
    pub chapter_ref: String,
    pub snapshot: CharacterStateDetail,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Default)]
pub struct CharacterStateDetail {
    #[serde(default)]
    pub emotional_state: String,
    #[serde(default)]
    pub physical_state: String,
    #[serde(default)]
    pub power_level: String,
    #[serde(default)]
    pub key_possessions: Vec<String>,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub current_goals: Vec<String>,
    #[serde(default)]
    pub secrets_known: Vec<String>,
}

/// 状态文件顶层结构
#[derive(Serialize, Deserialize, Debug, Default)]
pub(super) struct CharacterStatesFile {
    pub states: Vec<CharacterStateSnapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delta_origins: Vec<DeltaStateOrigin>,
}

/// Keep undo information next to the snapshot so saving a new file cannot
/// leave its provenance out of sync. The snapshots sent to the UI are unchanged.
#[derive(Serialize, Deserialize, Debug)]
pub(super) struct DeltaStateOrigin {
    pub before: Option<CharacterStateSnapshot>,
    pub applied: CharacterStateSnapshot,
}

fn get_states_path(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path)
        .join("knowledge")
        .join("character_states.yaml")
}

/// 读取所有人物状态快照
pub fn read_all_character_states(project_path: &str) -> Vec<CharacterStateSnapshot> {
    read_character_state_file(project_path)
        .unwrap_or_default()
        .states
}

pub(super) fn read_character_state_file(project_path: &str) -> Result<CharacterStatesFile, String> {
    match std::fs::read_to_string(get_states_path(project_path)) {
        Ok(content) => serde_yaml::from_str(&content)
            .map_err(|e| format!("人物状态文件无法解析，已保留原文件: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CharacterStatesFile::default()),
        Err(e) => Err(format!("读取人物状态失败: {e}")),
    }
}

pub fn write_all_character_states(
    project_path: &str,
    states: &[CharacterStateSnapshot],
) -> Result<(), String> {
    let mut wrapper = read_character_state_file(project_path)?;
    // An author edit supersedes the automatic snapshot. Never undo it later.
    wrapper
        .delta_origins
        .retain(|origin| states.contains(&origin.applied));
    wrapper.states = states.to_vec();
    write_character_state_file(project_path, &wrapper)
}

pub(super) fn write_character_state_file(
    project_path: &str,
    wrapper: &CharacterStatesFile,
) -> Result<(), String> {
    let path = get_states_path(project_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败: {}", e))?;
    }
    let yaml_str =
        serde_yaml::to_string(wrapper).map_err(|e| format!("序列化人物状态失败: {}", e))?;
    std::fs::write(&path, yaml_str).map_err(|e| format!("写入人物状态失败: {}", e))?;
    Ok(())
}

/// 列出人物状态快照（可按角色名或章节过滤）
#[tauri::command]
pub async fn list_character_states(
    project_path: String,
    character_name: Option<String>,
    chapter_ref: Option<String>,
) -> Result<Vec<CharacterStateSnapshot>, String> {
    let mut states = read_all_character_states(&project_path);

    if let Some(name) = character_name {
        states.retain(|s| s.character_name == name);
    }
    if let Some(ch) = chapter_ref {
        states.retain(|s| s.chapter_ref == ch);
    }

    Ok(states)
}

/// 获取某角色的最新状态快照
#[tauri::command]
pub async fn get_latest_character_state(
    project_path: String,
    character_name: String,
) -> Result<Option<CharacterStateSnapshot>, String> {
    let states = read_all_character_states(&project_path);
    // 按 created_at 倒序取最近的
    let mut matching: Vec<_> = states
        .into_iter()
        .filter(|s| s.character_name == character_name)
        .collect();
    matching.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(matching.into_iter().next())
}

/// 保存/更新人物状态快照
#[tauri::command]
pub async fn save_character_state(
    project_path: String,
    state_json: String,
) -> Result<GenericResult, String> {
    let new_state: CharacterStateSnapshot =
        serde_json::from_str(&state_json).map_err(|e| format!("解析人物状态失败: {}", e))?;

    let mut states = read_all_character_states(&project_path);

    // 如果已有相同角色+相同章节的快照，更新之
    let mut updated = false;
    for s in &mut states {
        if s.character_name == new_state.character_name && s.chapter_ref == new_state.chapter_ref {
            *s = CharacterStateSnapshot {
                created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                ..new_state.clone()
            };
            updated = true;
            break;
        }
    }

    if !updated {
        states.push(CharacterStateSnapshot {
            created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            ..new_state
        });
    }

    write_all_character_states(&project_path, &states)?;

    Ok(GenericResult {
        success: true,
        data: Some("人物状态已保存".to_string()),
        error: None,
    })
}

/// 批量保存人物状态（用于章节知识提取后一次性写入多个角色状态）
#[tauri::command]
pub async fn batch_save_character_states(
    project_path: String,
    states_json: String,
) -> Result<GenericResult, String> {
    let new_states: Vec<CharacterStateSnapshot> =
        serde_json::from_str(&states_json).map_err(|e| format!("解析人物状态列表失败: {}", e))?;

    let mut all_states = read_all_character_states(&project_path);
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    for new_state in new_states {
        let mut updated = false;
        for s in &mut all_states {
            if s.character_name == new_state.character_name
                && s.chapter_ref == new_state.chapter_ref
            {
                *s = CharacterStateSnapshot {
                    created_at: now.clone(),
                    ..new_state.clone()
                };
                updated = true;
                break;
            }
        }
        if !updated {
            all_states.push(CharacterStateSnapshot {
                created_at: now.clone(),
                ..new_state
            });
        }
    }

    write_all_character_states(&project_path, &all_states)?;

    Ok(GenericResult {
        success: true,
        data: Some(format!("人物状态已批量保存")),
        error: None,
    })
}
