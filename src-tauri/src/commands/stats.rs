use serde::{Deserialize, Serialize};
use std::path::Path;
use std::fs;
use chrono::Local;

use super::common::GenericResult;
use super::outline::OutlineData;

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