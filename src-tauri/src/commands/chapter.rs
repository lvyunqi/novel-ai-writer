use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use super::common::GenericResult;
use super::summaries::{read_summary_store, refresh_summary_store_freshness, write_summary_store};

/// 章节信息条目
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChapterEntry {
    pub filename: String,
    pub title: String,
    pub volume: String,
}

/// 列出项目内所有章节文件
#[tauri::command]
pub async fn list_chapters(project_path: String) -> Result<Vec<ChapterEntry>, String> {
    Ok(chapter_entries(&project_path))
}

// A chapter without a heading can be a single very long line. Never load
// that line as metadata or expose its prose as a title in the chapter list.
const MAX_HEADING_BYTES: usize = 1024;

fn read_heading(reader: impl Read) -> Option<String> {
    let mut line = String::new();
    let mut prefix = BufReader::new(reader.take((MAX_HEADING_BYTES + 1) as u64));
    if prefix.read_line(&mut line).ok()? > MAX_HEADING_BYTES {
        return None;
    }
    let line = line.trim_start_matches('\u{feff}').trim();
    let title = if line.starts_with('#') {
        line.trim_start_matches('#').trim()
    } else {
        // Legacy exports may have a plain "第一章 雾港" heading.
        let (number, rest) = line.strip_prefix('第')?.split_once('章')?;
        if number.is_empty()
            || !number
                .chars()
                .all(|ch| ch.is_ascii_digit() || "零〇一二两三四五六七八九十百千".contains(ch))
            || (!rest.is_empty() && !rest.starts_with(char::is_whitespace))
        {
            return None;
        }
        line
    };
    (!title.is_empty()).then(|| title.to_string())
}

pub(super) fn chapter_entries(project_path: &str) -> Vec<ChapterEntry> {
    let chapters_dir = Path::new(project_path).join("chapters");
    let mut entries = Vec::new();

    if !chapters_dir.exists() {
        return entries;
    }

    // 遍历 chapters 目录下 volume_* 子目录
    if let Ok(volumes) = std::fs::read_dir(&chapters_dir) {
        for vol_entry in volumes.flatten() {
            let vol_path = vol_entry.path();
            if vol_entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let vol_name = vol_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();

                // 遍历卷目录内的 .md 文件
                if let Ok(chapters) = std::fs::read_dir(&vol_path) {
                    for ch_entry in chapters.flatten() {
                        let ch_path = ch_entry.path();
                        if ch_entry.file_type().is_ok_and(|kind| kind.is_file())
                            && ch_path.extension().is_some_and(|e| e == "md")
                        {
                            let filename = ch_path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .to_string();

                            // 定位章节只需要标题，避免每次检索前加载整本小说。
                            let title = std::fs::File::open(&ch_path)
                                .ok()
                                .and_then(read_heading)
                                .unwrap_or_else(|| filename.trim_end_matches(".md").to_string());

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

    entries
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headings_are_bounded_and_prose_is_never_a_title() {
        assert_eq!(
            read_heading("\u{feff} ## 雾港\r\n正文".as_bytes()).as_deref(),
            Some("雾港")
        );
        assert_eq!(
            read_heading("第一章 雾港\n正文".as_bytes()).as_deref(),
            Some("第一章 雾港")
        );
        assert_eq!(read_heading("第一章里提过。\n".as_bytes()), None);
        assert_eq!(read_heading("这只是正文。\n".as_bytes()), None);
        assert_eq!(read_heading("# \r\n正文".as_bytes()), None);
        for prefix in ["", "# "] {
            let source = format!("{prefix}{}", "x".repeat(1_000_000));
            let mut reader = std::io::Cursor::new(source.as_bytes());
            assert!(read_heading(&mut reader).is_none());
            assert!(reader.position() <= (MAX_HEADING_BYTES + 1) as u64);
        }
    }
}
