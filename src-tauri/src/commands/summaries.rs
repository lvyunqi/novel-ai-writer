use serde::{Deserialize, Serialize};
use std::path::Path;
use std::fs;

use super::common::GenericResult;

// =====================================================================
// 层级摘要系统 (Tiered Summary)
// =====================================================================

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct TieredSummary {
    pub id: String,
    pub volume: String,
    pub tier: u8, // 1=阶段简报, 2=卷期提纲, 3=终极卷理
    pub start_chapter: usize,
    pub end_chapter: usize,
    pub title: String,
    pub content: String,
    pub created_at: String,
    pub sub_summary_ids: Vec<String>, // 关联的下级摘要 ID
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct TieredSummaryStore {
    pub summaries: Vec<TieredSummary>,
}

pub fn read_summary_store(project_path: &str) -> TieredSummaryStore {
    let path = Path::new(project_path).join("summaries").join("tiered_summaries.json");
    if let Ok(content) = fs::read_to_string(path) {
        serde_json::from_str(&content).unwrap_or_default()
    } else {
        TieredSummaryStore::default()
    }
}

pub fn write_summary_store(project_path: &str, store: &TieredSummaryStore) -> Result<(), String> {
    let dir = Path::new(project_path).join("summaries");
    if !dir.exists() {
        let _ = fs::create_dir_all(&dir);
    }
    let path = dir.join("tiered_summaries.json");
    let json = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_summaries(project_path: String) -> Result<Vec<TieredSummary>, String> {
    let store = read_summary_store(&project_path);
    Ok(store.summaries)
}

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