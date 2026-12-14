use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use super::agent_context::sanitize_fs_name;
use super::common::GenericResult;
use super::llm_shared::LlmTokenUsage;
use super::outline::OutlineData;

// =====================================================================
//  写作进度统计 (Writing Statistics)
// =====================================================================

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct DailyStat {
    pub date: String,
    pub word_count: u32,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct DailyTokenUsage {
    pub date: String,
    pub request_count: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cache_read_tokens: u64,
    pub cached_tokens: u64,
    pub cache_miss_tokens: u64,
    pub cache_write_tokens: u64,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct WritingHistory {
    pub history: Vec<DailyStat>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct TokenUsageHistory {
    pub records: Vec<LlmTokenUsage>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct TokenUsageSummary {
    pub request_count: u32,
    pub total_prompt_tokens: u64,
    pub total_completion_tokens: u64,
    pub total_tokens: u64,
    pub total_cache_read_tokens: u64,
    pub total_cached_tokens: u64,
    pub total_cache_miss_tokens: u64,
    pub total_cache_write_tokens: u64,
    pub total_reasoning_tokens: u64,
    pub cache_hit_ratio: f64,
    pub today_total_tokens: u64,
    pub today_cache_read_tokens: u64,
    pub today_cached_tokens: u64,
    pub today_cache_miss_tokens: u64,
    pub today_cache_write_tokens: u64,
    pub recent_daily: Vec<DailyTokenUsage>,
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
    pub token_usage: TokenUsageSummary,
}

fn get_word_count(content: &str) -> u32 {
    // 粗略统计非空白字符
    content.chars().filter(|c| !c.is_whitespace()).count() as u32
}

fn get_history_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path).join("stats").join("history.json")
}

fn get_token_usage_file(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path)
        .join("stats")
        .join("token_usage.json")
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
    let content =
        serde_json::to_string_pretty(history).map_err(|e| format!("序列化历史记录失败: {}", e))?;
    fs::write(path, content).map_err(|e| format!("写入历史记录失败: {}", e))?;
    Ok(())
}

fn read_token_usage_history(project_path: &str) -> TokenUsageHistory {
    let path = get_token_usage_file(project_path);
    if let Ok(content) = fs::read_to_string(path) {
        serde_json::from_str(&content).unwrap_or_default()
    } else {
        TokenUsageHistory::default()
    }
}

fn save_token_usage_history(project_path: &str, history: &TokenUsageHistory) -> Result<(), String> {
    let path = get_token_usage_file(project_path);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let content = serde_json::to_string_pretty(history)
        .map_err(|e| format!("序列化 Token 统计失败: {}", e))?;
    fs::write(path, content).map_err(|e| format!("写入 Token 统计失败: {}", e))?;
    Ok(())
}

/// 记录项目内一次模型调用的 Token 消耗；无 usage 回传的兼容接口会自然跳过。
pub fn record_llm_token_usage(project_path: &str, usage: &LlmTokenUsage) -> Result<(), String> {
    if project_path.trim().is_empty() || usage.total_tokens == 0 {
        return Ok(());
    }

    let mut history = read_token_usage_history(project_path);
    history.records.push(usage.clone());
    if history.records.len() > 5000 {
        let overflow = history.records.len() - 5000;
        history.records.drain(0..overflow);
    }
    save_token_usage_history(project_path, &history)
}

fn summarize_token_usage(project_path: &str) -> TokenUsageSummary {
    let history = read_token_usage_history(project_path);
    let today = Local::now().format("%Y-%m-%d").to_string();
    let mut summary = TokenUsageSummary::default();
    let mut daily: BTreeMap<String, DailyTokenUsage> = BTreeMap::new();

    for record in history.records {
        let cache_read_tokens = record.cache_read_tokens.max(record.cached_tokens);
        let cache_miss_tokens = if record.cache_miss_tokens > 0 {
            record.cache_miss_tokens
        } else {
            record.prompt_tokens.saturating_sub(cache_read_tokens)
        };
        // 历史记录可能没有显式写入字段；汇总时用未命中量作为可解释的写入估算。
        let cache_write_tokens = if record.cache_write_tokens > 0 {
            record.cache_write_tokens
        } else {
            cache_miss_tokens
        };

        summary.request_count += 1;
        summary.total_prompt_tokens += record.prompt_tokens;
        summary.total_completion_tokens += record.completion_tokens;
        summary.total_tokens += record.total_tokens;
        summary.total_cache_read_tokens += cache_read_tokens;
        summary.total_cached_tokens += cache_read_tokens;
        summary.total_cache_miss_tokens += cache_miss_tokens;
        summary.total_cache_write_tokens += cache_write_tokens;
        summary.total_reasoning_tokens += record.reasoning_tokens;

        let date = record
            .created_at
            .get(0..10)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("unknown")
            .to_string();
        let entry = daily
            .entry(date.clone())
            .or_insert_with(|| DailyTokenUsage {
                date: date.clone(),
                ..Default::default()
            });
        entry.request_count += 1;
        entry.prompt_tokens += record.prompt_tokens;
        entry.completion_tokens += record.completion_tokens;
        entry.total_tokens += record.total_tokens;
        entry.cache_read_tokens += cache_read_tokens;
        entry.cached_tokens += cache_read_tokens;
        entry.cache_miss_tokens += cache_miss_tokens;
        entry.cache_write_tokens += cache_write_tokens;

        if date == today {
            summary.today_total_tokens += record.total_tokens;
            summary.today_cache_read_tokens += cache_read_tokens;
            summary.today_cached_tokens += cache_read_tokens;
            summary.today_cache_miss_tokens += cache_miss_tokens;
            summary.today_cache_write_tokens += cache_write_tokens;
        }
    }

    summary.cache_hit_ratio = if summary.total_prompt_tokens == 0 {
        0.0
    } else {
        summary.total_cached_tokens as f64 / summary.total_prompt_tokens as f64
    };

    let mut recent_daily: Vec<DailyTokenUsage> = daily.into_values().collect();
    if recent_daily.len() > 30 {
        recent_daily = recent_daily.split_off(recent_daily.len() - 30);
    }
    summary.recent_daily = recent_daily;
    summary
}

#[tauri::command]
pub async fn sync_writing_history(project_path: String) -> Result<GenericResult, String> {
    let stats = match get_writing_stats(project_path.clone()).await {
        Ok(s) => s,
        Err(e) => {
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
            })
        }
    };

    let mut history = read_history(&project_path);
    let today = Local::now().format("%Y-%m-%d").to_string();

    // 如果今天已记录，更新它，否则新增
    if let Some(entry) = history.history.iter_mut().find(|h| h.date == today) {
        entry.word_count = stats.total_words;
    } else {
        history.history.push(DailyStat {
            date: today,
            word_count: stats.total_words,
        });
    }

    // 只保留最近 30 天的历史
    if history.history.len() > 30 {
        history.history.remove(0);
    }

    save_history(&project_path, &history)?;

    Ok(GenericResult {
        success: true,
        data: Some("同步成功".to_string()),
        error: None,
    })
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
                    let chapter_filename = format!("{}.md", sanitize_fs_name(&ch.title));
                    let path = Path::new(&project_path)
                        .join("chapters")
                        .join(sanitize_fs_name(&vol.title))
                        .join(&chapter_filename);

                    if let Ok(content) = fs::read_to_string(path) {
                        let count = get_word_count(&content);
                        vol_words += count;
                        total_words += count;

                        if !content.trim().is_empty()
                            && matches!(ch.status.as_str(), "completed" | "revised")
                        {
                            vol_completed += 1;
                            total_chapters_completed += 1;
                        }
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
        token_usage: summarize_token_usage(&project_path),
    })
}
