use serde::{Deserialize, Serialize};
use std::path::Path;

use super::common::GenericResult;
use super::summaries::{read_summary_store, refresh_summary_store_freshness, write_summary_store};

/// 章节信息条目
#[derive(Serialize, Deserialize, Debug)]
pub struct ChapterEntry {
    pub filename: String,
    pub title: String,
    pub volume: String,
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
        Ok(_) => {
            // 保存章节后只刷新摘要状态，不自动调用模型重写摘要，避免质检前污染长期记忆。
            let mut summary_store = read_summary_store(&project_path);
            if refresh_summary_store_freshness(&project_path, &mut summary_store) {
                let _ = write_summary_store(&project_path, &summary_store);
            }

            Ok(GenericResult {
                success: true,
                data: Some("章节保存成功".to_string()),
                error: None,
            })
        }
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("保存章节失败: {}", e)),
        }),
    }
}
