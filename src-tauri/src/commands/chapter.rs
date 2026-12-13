use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use super::common::{atomic_write, content_revision, write_lock, GenericResult};
use super::summaries::{read_summary_store, refresh_summary_store_freshness, write_summary_store};

/// 章节信息条目
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChapterEntry {
    pub filename: String,
    pub title: String,
    pub volume: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChapterSaveResult {
    pub success: bool,
    pub data: Option<String>,
    pub error: Option<String>,
    pub revision: Option<String>,
}

fn safe_component(value: &str, label: &str) -> Result<(), String> {
    let path = Path::new(value);
    if value.is_empty()
        || path.is_absolute()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\\')
        || value.contains('\0')
        || value.chars().any(|ch| ch == ':')
    {
        return Err(format!("{label} 路径组件无效"));
    }
    Ok(())
}

fn chapter_path(
    project_path: &str,
    volume: &str,
    filename: &str,
) -> Result<std::path::PathBuf, String> {
    safe_component(volume, "卷名")?;
    safe_component(filename, "文件名")?;
    if !filename.ends_with(".md") {
        return Err("章节文件必须使用 .md 扩展名".to_string());
    }
    let root = Path::new(project_path);
    if !root.is_absolute() {
        return Err("项目路径必须是绝对路径".to_string());
    }
    let mut path = root.to_owned();
    for component in ["chapters", volume, filename] {
        path.push(component);
        match path.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => return Err("不能通过符号链接访问章节".into()),
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            Err(e) => return Err(format!("检查章节路径失败: {e}")),
        }
    }
    Ok(path)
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
    let chapter_path = match chapter_path(&project_path, &volume, &filename) {
        Ok(path) => path,
        Err(error) => {
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(error),
            })
        }
    };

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

const MISSING_REVISION: &str = "missing";

impl ChapterSaveResult {
    fn failure(error: String) -> Self {
        Self {
            success: false,
            data: None,
            error: Some(error),
            revision: None,
        }
    }
}

fn current_version(path: &Path) -> Result<(String, String), String> {
    match std::fs::read_to_string(path) {
        Ok(content) => {
            let revision = content_revision(&content);
            Ok((content, revision))
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok((String::new(), MISSING_REVISION.into())),
        Err(e) => Err(format!("读取章节失败: {e}")),
    }
}

/// An absent file and a saved, intentionally blank chapter have distinct revisions.
#[tauri::command]
pub async fn read_chapter_versioned(
    project_path: String,
    volume: String,
    filename: String,
) -> Result<ChapterSaveResult, String> {
    let read =
        chapter_path(&project_path, &volume, &filename).and_then(|path| current_version(&path));
    Ok(match read {
        Ok((content, revision)) => ChapterSaveResult {
            success: true,
            data: Some(content),
            revision: Some(revision),
            error: None,
        },
        Err(error) => ChapterSaveResult::failure(error),
    })
}

fn commit_chapter(
    project_path: &str,
    volume: &str,
    filename: &str,
    content: &str,
    expected: Option<&str>,
    chapter_id: Option<&str>,
) -> Result<ChapterSaveResult, String> {
    let lock = write_lock(project_path);
    let _guard = lock
        .lock()
        .map_err(|_| "章节保存中断，请重新打开项目".to_string())?;
    let path = chapter_path(project_path, volume, filename)?;
    if let Some(id) = chapter_id {
        super::outline::verify_chapter_target(project_path, id, volume, filename)?;
    }
    if let Some(expected) = expected {
        let (_, current) = current_version(&path)?;
        if expected != current {
            let mut conflict = ChapterSaveResult::failure(
                "章节已被其他编辑修改或删除，请重新载入后比较版本".into(),
            );
            conflict.revision = Some(current);
            return Ok(conflict);
        }
    }
    atomic_write(&path, content.as_bytes()).map_err(|e| format!("保存章节失败: {e}"))?;
    // Preserve summary invalidation on both the legacy and versioned paths.
    let mut store = read_summary_store(project_path);
    if refresh_summary_store_freshness(project_path, &mut store) {
        let _ = write_summary_store(project_path, &store);
    }
    Ok(ChapterSaveResult {
        success: true,
        data: Some("章节保存成功".into()),
        revision: Some(content_revision(content)),
        error: None,
    })
}

#[tauri::command]
pub async fn save_chapter_versioned(
    project_path: String,
    volume: String,
    filename: String,
    content: String,
    expected_revision: String,
    chapter_id: Option<String>,
) -> Result<ChapterSaveResult, String> {
    Ok(commit_chapter(
        &project_path,
        &volume,
        &filename,
        &content,
        Some(&expected_revision),
        chapter_id.as_deref(),
    )
    .unwrap_or_else(ChapterSaveResult::failure))
}

/// Compatibility path for unversioned clients. Shares the same project lock.
#[tauri::command]
pub async fn save_chapter(
    project_path: String,
    volume: String,
    filename: String,
    content: String,
) -> Result<GenericResult, String> {
    let result = commit_chapter(&project_path, &volume, &filename, &content, None, None)
        .unwrap_or_else(ChapterSaveResult::failure);
    Ok(GenericResult {
        success: result.success,
        data: result.data,
        error: result.error,
    })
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

    #[test]
    fn unsafe_chapter_components_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        assert!(chapter_path(root, "volume_1", "chapter_1.md").is_ok());
        assert!(chapter_path(root, "..", "chapter_1.md").is_err());
        assert!(chapter_path(root, "volume_1", "..\\secret.md").is_err());
        assert!(chapter_path(root, "volume_1", "secret.txt").is_err());
        assert!(chapter_path("relative", "volume_1", "chapter_1.md").is_err());
    }

    #[tokio::test]
    async fn chapter_cas_distinguishes_missing_blank_replaced_deleted_and_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let read = || read_chapter_versioned(root.into(), "卷一".into(), "章一.md".into());
        let write = |content, revision: &str| {
            commit_chapter(root, "卷一", "章一.md", content, Some(revision), None).unwrap()
        };
        let path = chapter_path(root, "卷一", "章一.md").unwrap();
        let new = read().await.unwrap();
        assert!(new.success);
        assert_eq!(new.data.as_deref(), Some(""));
        assert_eq!(new.revision.as_deref(), Some(MISSING_REVISION));
        let blank = write("", MISSING_REVISION).revision.unwrap();
        assert_eq!(blank, content_revision(""));
        assert!(!write("旧稿", MISSING_REVISION).success);
        let saved = write("新稿", &blank);
        assert!(saved.success);
        assert_eq!(saved.revision, read().await.unwrap().revision);
        assert!(!write("旧稿", &blank).success);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "新稿");
        std::fs::remove_file(&path).unwrap();
        assert!(!write("旧稿", &saved.revision.unwrap()).success);
        assert!(!path.exists());
        std::fs::write(&path, [0xff]).unwrap();
        assert!(!read().await.unwrap().success);
        assert!(commit_chapter(root, "卷一", "章一.md", "旧稿", Some(&blank), None).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [0xff]);
    }

    #[test]
    fn first_save_rejects_a_stale_editor_after_outline_rename() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        std::fs::write(dir.path().join("outline.yaml"),
            r#"{"volumes":[{"id":"v","level":1,"title":"卷一","children":[{"id":"a","level":2,"title":"新名"}]}]}"#).unwrap();
        let save = |name| {
            commit_chapter(
                root,
                "卷一",
                name,
                "正文",
                Some(MISSING_REVISION),
                Some("a"),
            )
        };
        assert!(save("旧名.md").is_err());
        assert!(!dir.path().join("chapters/卷一/旧名.md").exists());
        assert!(save("新名.md").unwrap().success);
    }

    #[test]
    fn concurrent_editors_cannot_both_commit_the_same_revision() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let start = std::sync::Barrier::new(2);
        let write = |text| {
            start.wait();
            commit_chapter(root, "卷一", "章一.md", text, Some(MISSING_REVISION), None).unwrap()
        };
        std::thread::scope(|scope| {
            let a = scope.spawn(|| write("甲"));
            let b = scope.spawn(|| write("乙"));
            let first = a.join().unwrap();
            let second = b.join().unwrap();
            assert_ne!(first.success, second.success);
            assert_eq!(first.revision, second.revision);
        });
    }

    #[test]
    fn failed_replace_preserves_the_original_and_cleans_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("章一.md");
        std::fs::create_dir(&dest).unwrap();
        assert!(atomic_write(&dest, "新稿".as_bytes()).is_err());
        assert!(dest.is_dir());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
