use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::agent_context::sanitize_fs_name;
use super::common::{atomic_write, content_revision, write_lock, GenericResult};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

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

fn outline_version(project: &str) -> Result<(Value, String), String> {
    match std::fs::read_to_string(Path::new(project).join("outline.yaml")) {
        Ok(text) => Ok((
            serde_yaml::from_str(&text).map_err(|e| format!("大纲格式错误: {e}"))?,
            content_revision(&text),
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok((Value::Null, "missing".into())),
        Err(e) => Err(format!("无法读取大纲: {e}")),
    }
}

/// Existence is distinct from completion. The editor overlays its IndexedDB drafts.
#[tauri::command]
pub async fn studio_snapshot(project_path: String) -> Result<Value, String> {
    let lock = write_lock(&project_path);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (outline, revision) = outline_version(&project_path)?;
    let mut files = HashMap::new();
    let mut seen = HashSet::new();
    let root = Path::new(&project_path).join("chapters");
    if !outline.is_null() {
        for (id, path) in manuscript_paths(&outline)? {
            if path.components().count() != 2 {
                continue;
            }
            if !seen.insert(path.to_string_lossy().to_lowercase()) {
                return Err("同卷章名冲突，请先在大纲中核对。".into());
            }
            if let Some(folder) = path.parent() {
                if matches!(folder.to_str(), Some(".") | Some("..")) {
                    return Err("卷名不可用".into());
                }
            }
            let target = root.join(&path);
            match target.symlink_metadata() {
                Ok(meta) if meta.is_file() => {
                    files.insert(id, meta.len());
                }
                Ok(_) => return Err("章节路径不是普通文件".into()),
                Err(e) if e.kind() == ErrorKind::NotFound => (),
                Err(e) => return Err(format!("读取章节信息失败: {e}")),
            }
        }
    }
    let unlinked = if seen.is_empty() {
        super::chapter::chapter_entries(&project_path).len()
    } else {
        0
    };
    Ok(json!({"outline":outline,"revision":revision,"files":files,"unlinked":unlinked}))
}

/// Rebuild only a missing table of contents from existing, unambiguous paths.
/// A heading in the manuscript may differ from its filename. It must not rename it.
#[tauri::command]
pub async fn studio_link_manuscripts(
    project_path: String,
    title: String,
    expected_revision: String,
) -> Result<usize, String> {
    let lock = write_lock(&project_path);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut outline, revision) = outline_version(&project_path)?;
    if revision != expected_revision
        || (!outline.is_null() && !manuscript_paths(&outline)?.is_empty())
    {
        return Err("大纲已存在或已变更，请核对后再继续。".into());
    }
    let mut chapters = super::chapter::chapter_entries(&project_path);
    chapters.sort_by_key(super::story_scope::legacy_order);
    let count = chapters.len();
    if count == 0 {
        return Err("没有可关联的原稿".into());
    }
    let mut volumes: Vec<Value> = vec![];
    let mut seen = HashSet::new();
    for entry in chapters {
        let name = entry
            .filename
            .strip_suffix(".md")
            .ok_or("章节文件类型无效")?;
        if name.trim().is_empty()
            || sanitize_fs_name(name) != name
            || sanitize_fs_name(&entry.volume) != entry.volume
            || !seen.insert((entry.volume.to_lowercase(), name.to_lowercase()))
        {
            return Err("原稿路径含不兼容或重复名称，请先核对。".into());
        }
        if volumes.last().is_none_or(|v| v["title"] != entry.volume) {
            volumes.push(json!({"id":uuid::Uuid::new_v4().to_string(),"level":1,"title":entry.volume,"children":[]}));
        }
        volumes.last_mut().unwrap()["children"].as_array_mut().unwrap().push(
            json!({"id":uuid::Uuid::new_v4().to_string(),"level":2,"title":name,"status":"in_progress","summary":"","children":[]})
        );
    }
    if outline.is_null() {
        outline = json!({"title":title});
    }
    outline["volumes"] = json!(volumes);
    outline["total_target_chapters"] =
        json!(count.max(outline["total_target_chapters"].as_u64().unwrap_or(0) as usize));
    let yaml = serde_yaml::to_string(&outline).map_err(|e| e.to_string())?;
    atomic_write(
        &Path::new(&project_path).join("outline.yaml"),
        yaml.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    Ok(count)
}

/// A planner may only change the outline it inspected. Never silently detach
/// existing chapters, including chapters with local-only drafts.
#[tauri::command]
pub async fn studio_save_outline(
    project_path: String,
    expected_revision: String,
    outline: Value,
) -> Result<String, String> {
    let lock = write_lock(&project_path);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (old, revision) = outline_version(&project_path)?;
    if revision != expected_revision {
        return Err("大纲已被修改，未覆盖。请重新规划。".into());
    }
    let before = if old.is_null() {
        HashMap::new()
    } else {
        manuscript_paths(&old)?
    };
    let after = manuscript_paths(&outline)?;
    if before.iter().any(|(id, path)| after.get(id) != Some(path)) {
        return Err("对话不能删除或迁移原有章节".into());
    }
    guard_title_changes(&project_path, &before, &outline)?;
    let yaml = serde_yaml::to_string(&outline).map_err(|e| e.to_string())?;
    atomic_write(
        &Path::new(&project_path).join("outline.yaml"),
        yaml.as_bytes(),
    )
    .map_err(|e| format!("写入大纲失败: {e}"))?;
    Ok(content_revision(&yaml))
}

/// 保存项目大纲 (接收 JSON 字符串, 转为 YAML 写入磁盘)
#[tauri::command]
pub async fn save_outline(
    project_path: String,
    outline_json: String,
) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    // 解析 JSON → serde Value → 序列化为 YAML
    let value: serde_json::Value =
        serde_json::from_str(&outline_json).map_err(|e| format!("大纲 JSON 解析失败: {}", e))?;

    let yaml_str =
        serde_yaml::to_string(&value).map_err(|e| format!("大纲 YAML 序列化失败: {}", e))?;

    let lock = write_lock(&project_path);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = match std::fs::read_to_string(&outline_path) {
        Ok(text) => {
            let old: Value =
                serde_yaml::from_str(&text).map_err(|e| format!("解析原大纲失败: {e}"))?;
            manuscript_paths(&old)?
        }
        Err(e) if e.kind() == ErrorKind::NotFound => HashMap::new(),
        Err(e) => return Err(format!("读取原大纲失败: {e}")),
    };
    if let Err(message) = guard_title_changes(&project_path, &before, &value) {
        return reject(message);
    }
    match atomic_write(&outline_path, yaml_str.as_bytes()) {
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

fn reject(message: String) -> Result<GenericResult, String> {
    Ok(GenericResult {
        success: false,
        data: None,
        error: Some(message),
    })
}

// Mirror chapterPaths.ts. Subsections are metadata and have no manuscript path.
fn manuscript_paths(outline: &Value) -> Result<HashMap<String, PathBuf>, String> {
    let mut paths = HashMap::new();
    let mut register = |node: &Value, parent: Option<&Path>| -> Result<PathBuf, String> {
        let id = node["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or("卷或章节缺少 ID")?;
        let title = node["title"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("卷名或章名不能为空")?;
        let name = sanitize_fs_name(title);
        let path = match parent {
            Some(folder) => folder.join(format!("{name}.md")),
            None if name.trim_end_matches([' ', '.']).is_empty() => {
                return Err("卷名不可用作目录名".into())
            }
            None => PathBuf::from(name),
        };
        if paths.insert(id.to_owned(), path.clone()).is_some() {
            return Err(format!("卷或章节 ID 重复: {id}"));
        }
        Ok(path)
    };
    for volume in outline["volumes"].as_array().ok_or("大纲缺少卷列表")? {
        let folder = register(volume, None)?;
        if let Some(children) = volume.get("children") {
            for chapter in children.as_array().ok_or("章节列表格式无效")? {
                register(chapter, Some(&folder))?;
            }
        }
    }
    Ok(paths)
}

// Resolve by stable ID inside the same project lock as the chapter write.
pub(super) fn verify_chapter_target(
    project: &str,
    id: &str,
    volume: &str,
    filename: &str,
) -> Result<(), String> {
    let text = std::fs::read_to_string(Path::new(project).join("outline.yaml"))
        .map_err(|e| format!("无法核对章节位置: {e}"))?;
    let outline: Value = serde_yaml::from_str(&text).map_err(|e| format!("无法解析大纲: {e}"))?;
    let paths = manuscript_paths(&outline)?;
    let expected = Path::new(volume).join(filename);
    if paths.get(id) != Some(&expected) {
        return Err("章节已移动、改名或删除，请重新载入大纲并检查本地草稿。".into());
    }
    Ok(())
}

// Called inside write_lock, shared with the versioned and legacy chapter writers.
// Until files can be migrated atomically with the outline, refuse to orphan or
// adopt an existing manuscript, including a deliberately saved blank chapter.
fn guard_title_changes(
    project_path: &str,
    before: &HashMap<String, PathBuf>,
    after: &Value,
) -> Result<(), String> {
    let root = Path::new(project_path).join("chapters");
    let mut occupied = HashMap::new();
    for (id, path) in manuscript_paths(after)? {
        let previous = before.get(&id);
        let changed = previous != Some(&path);
        // Keep legacy duplicates editable, but never introduce a new collision.
        let key: Vec<_> = path
            .iter()
            .map(|part| {
                part.to_string_lossy()
                    .trim_end_matches([' ', '.'])
                    .to_lowercase()
            })
            .collect();
        if let Some(other_changed) = occupied.insert(key, changed) {
            if changed || other_changed {
                return Err(format!(
                    "卷名或同卷章名重复，文件路径冲突: {}",
                    path.display()
                ));
            }
        }
        if !changed {
            continue;
        }
        for relative in previous.into_iter().chain([&path]) {
            let target = root.join(relative);
            let meta = match target.symlink_metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("无法检查正文路径 {}: {e}", relative.display())),
            };
            if relative.components().count() == 1
                && meta.is_dir()
                && std::fs::read_dir(&target)
                    .map_err(|e| format!("无法检查卷目录: {e}"))?
                    .next()
                    .is_none()
            {
                continue;
            }
            return Err(format!(
                "{} 已有正文或文件，无法更改卷名或章名。大纲未写入。",
                relative.display()
            ));
        }
    }
    Ok(())
}

// Keep extension fields when patching a node. All checks and edits happen
// on a private copy inside one project lock, before replacing outline.yaml.
struct Patch {
    id: String,
    expected_title: Option<String>,
    expected_summary: Option<String>,
    changes: Value,
}

fn commit_patches(
    project_path: &str,
    patches: Vec<Patch>,
    chapters_only: bool,
) -> Result<GenericResult, String> {
    let mut pending = HashMap::new();
    for patch in &patches {
        if patch.id.trim().is_empty() || pending.insert(patch.id.as_str(), patch).is_some() {
            return reject("目标 ID 为空或重复，未写入大纲".into());
        }
        if chapters_only
            && ["title", "summary"].iter().any(|key| {
                patch.changes[*key]
                    .as_str()
                    .is_some_and(|s| s.trim().is_empty())
            })
        {
            return reject("生成的标题或摘要不能为空".into());
        }
    }
    if pending.is_empty() {
        return reject("没有待更新节点".into());
    }
    let lock = write_lock(project_path);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = Path::new(project_path).join("outline.yaml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("读取大纲失败: {e}"))?;
    let mut outline: Value =
        serde_yaml::from_str(&text).map_err(|e| format!("解析大纲失败: {e}"))?;
    let before = if patches
        .iter()
        .any(|patch| patch.changes["title"].is_string())
    {
        match manuscript_paths(&outline) {
            Ok(paths) => Some(paths),
            Err(message) => return reject(message),
        }
    } else {
        None
    };
    let mut seen = HashSet::new();
    let Some(volumes) = outline.get_mut("volumes") else {
        return reject("大纲缺少卷列表".into());
    };
    let mut stack = vec![volumes];
    while let Some(nodes) = stack.pop() {
        let Some(nodes) = nodes.as_array_mut() else {
            return reject("大纲节点列表格式无效".into());
        };
        for node in nodes {
            let Some(id) = node["id"].as_str() else {
                return reject("大纲包含缺失 ID 的节点".into());
            };
            if let Some(patch) = pending.get(id) {
                if !seen.insert(id.to_owned())
                    || (chapters_only && node["level"].as_i64() != Some(2))
                {
                    return reject(format!("章节 ID 重复或层级不符: {id}"));
                }
                if patch
                    .expected_title
                    .as_deref()
                    .is_some_and(|title| node["title"].as_str() != Some(title))
                    || patch
                        .expected_summary
                        .as_deref()
                        .is_some_and(|summary| node["summary"].as_str().unwrap_or("") != summary)
                {
                    return reject(format!("章节 {id} 已修改，请刷新后再生成"));
                }
                for (key, value) in patch.changes.as_object().expect("patch fields") {
                    if !value.is_null() {
                        node[key] = value.clone();
                    }
                }
            }
            if let Some(children) = node.get_mut("children") {
                stack.push(children);
            }
        }
    }
    if seen.len() != patches.len() {
        return reject("部分目标已不存在，本批未写入。请刷新大纲。".into());
    }
    if let Some(before) = before {
        if let Err(message) = guard_title_changes(project_path, &before, &outline) {
            return reject(message);
        }
    }
    let yaml = serde_yaml::to_string(&outline).map_err(|e| format!("序列化大纲失败: {e}"))?;
    atomic_write(&path, yaml.as_bytes()).map_err(|e| format!("写入大纲失败: {e}"))?;
    Ok(GenericResult {
        success: true,
        data: Some(format!("更新了 {} 个节点", seen.len())),
        error: None,
    })
}

#[tauri::command]
pub async fn update_outline_node(
    project_path: String,
    node_id: String,
    expected_title: Option<String>,
    expected_summary: Option<String>,
    title: Option<String>,
    summary: Option<String>,
    status: Option<String>,
    key_events: Option<Vec<String>>,
    characters_involved: Option<Vec<String>>,
    custom_requirements: Option<String>,
) -> Result<GenericResult, String> {
    commit_patches(
        &project_path,
        vec![Patch {
            id: node_id,
            expected_title,
            expected_summary,
            changes: json!({ "title":title, "summary":summary, "status":status,
            "key_events":key_events, "characters_involved":characters_involved,
            "custom_requirements":custom_requirements }),
        }],
        false,
    )
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChapterSummaryUpdate {
    pub chapter_id: String,
    pub expected_title: Option<String>,
    pub expected_summary: Option<String>,
    pub summary: String,
    pub key_events: Option<Vec<String>>,
    pub characters_involved: Option<Vec<String>>,
    pub custom_requirements: Option<String>,
}

#[tauri::command]
pub async fn batch_update_chapter_summaries(
    project_path: String,
    updates: Vec<ChapterSummaryUpdate>,
) -> Result<GenericResult, String> {
    let patches = updates
        .into_iter()
        .map(|u| Patch {
            id: u.chapter_id,
            expected_title: u.expected_title,
            expected_summary: u.expected_summary,
            changes: json!({
                "summary": u.summary,
                "key_events": u.key_events,
                "characters_involved": u.characters_involved,
                "custom_requirements": u.custom_requirements,
            }),
        })
        .collect();
    commit_patches(&project_path, patches, true)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChapterTitleUpdate {
    pub chapter_id: String,
    pub expected_title: Option<String>,
    pub expected_summary: Option<String>,
    pub title: String,
}

#[tauri::command]
pub async fn batch_update_chapter_titles(
    project_path: String,
    updates: Vec<ChapterTitleUpdate>,
) -> Result<GenericResult, String> {
    let patches = updates
        .into_iter()
        .map(|u| Patch {
            id: u.chapter_id,
            expected_title: u.expected_title,
            expected_summary: u.expected_summary,
            changes: json!({"title":u.title}),
        })
        .collect();
    commit_patches(&project_path, patches, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn patch(id: &str) -> Patch {
        let title = if id == "b" { "风" } else { "雪" };
        Patch {
            id: id.into(),
            expected_title: Some("雨".into()),
            expected_summary: Some("".into()),
            changes: json!({"title":title,"summary":null}),
        }
    }
    const BOOK: &str = r#"{"title":"书","volumes":[{"id":"v","level":1,"title":"卷","children":[{"level":2,"id":"a","title":"雨","extra":7},{"level":2,"id":"b","title":"雨"}]}]}"#;
    #[test]
    fn partial_missing_repeated_and_stale_batches_leave_outline_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outline.yaml");
        let root = dir.path().to_str().unwrap();
        std::fs::write(&path, BOOK).unwrap();
        for updates in [
            vec![patch("a"), patch("missing")],
            vec![patch("a"), patch("a")],
            vec![patch("v")],
            vec![],
        ] {
            assert!(!commit_patches(root, updates, true).unwrap().success);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), BOOK);
        }
        assert!(
            commit_patches(root, vec![patch("a")], true)
                .unwrap()
                .success
        );
        let after = std::fs::read_to_string(&path).unwrap();
        let value: Value = serde_yaml::from_str(&after).unwrap();
        let first = &value["volumes"][0]["children"][0];
        assert_eq!(first["title"], "雪");
        assert_eq!(first["extra"], 7);
        assert!(
            !commit_patches(root, vec![patch("b"), patch("a")], true)
                .unwrap()
                .success
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
    }

    #[test]
    fn concurrent_batches_merge_different_chapters() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outline.yaml");
        std::fs::write(&path, BOOK).unwrap();
        std::thread::scope(|s| {
            for id in ["a", "b"] {
                let root = dir.path().to_str().unwrap();
                s.spawn(move || {
                    assert!(commit_patches(root, vec![patch(id)], true).unwrap().success)
                });
            }
        });
        let value: Value = serde_yaml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(value["volumes"][0]["children"][0]["title"], "雪");
        assert_eq!(value["volumes"][0]["children"][1]["title"], "风");
    }

    const DISTINCT: &str = r#"{"volumes":[{"id":"v","level":1,"title":"卷/一","children":[{"level":2,"id":"a","title":"雨?"},{"level":2,"id":"b","title":"Moon"}]},{"id":"w","level":1,"title":"卷二","children":[{"level":2,"id":"c","title":"雪"}]}]}"#;

    fn rename(id: &str, title: &str) -> Patch {
        Patch {
            id: id.into(),
            expected_title: None,
            expected_summary: None,
            changes: json!({"title":title}),
        }
    }

    #[tokio::test]
    async fn studio_recovers_missing_outline_without_renaming_or_finalizing() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().to_str().unwrap().to_owned();
        let folder = root.path().join("chapters/第一卷");
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["第10章.md", "第2章.md"] {
            std::fs::write(folder.join(name), "# 不是文件名\n原文").unwrap();
        }
        assert_eq!(studio_snapshot(path.clone()).await.unwrap()["unlinked"], 2);
        assert_eq!(
            studio_link_manuscripts(path.clone(), "旧书".into(), "missing".into())
                .await
                .unwrap(),
            2
        );
        let book = studio_snapshot(path.clone()).await.unwrap();
        let chapter = &book["outline"]["volumes"][0]["children"][0];
        assert_eq!(chapter["title"], "第2章");
        assert_eq!(chapter["status"], "in_progress");
        assert!(
            studio_link_manuscripts(path, "新书".into(), "missing".into())
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("第2章.md")).unwrap(),
            "# 不是文件名\n原文"
        );
    }

    #[tokio::test]
    async fn studio_rejects_stale_plan_and_missing_ids() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap().to_owned();
        let data: Value = serde_json::from_str(DISTINCT).unwrap();
        let version = studio_save_outline(root.clone(), "missing".into(), data.clone())
            .await
            .unwrap();
        let folder = dir.path().join("chapters/卷_一");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("雨_.md"), "未定稿").unwrap();
        let snapshot = studio_snapshot(root.clone()).await.unwrap();
        assert_eq!(snapshot["revision"], version);
        assert_eq!(snapshot["files"]["a"], 9);
        assert!(
            studio_save_outline(root.clone(), version.clone(), json!({"volumes":[]}))
                .await
                .is_err()
        );
        std::fs::write(
            dir.path().join("outline.yaml"),
            DISTINCT.replace("Moon", "Sun"),
        )
        .unwrap();
        assert!(studio_save_outline(root.clone(), version, data)
            .await
            .is_err());
        assert_eq!(
            studio_snapshot(root).await.unwrap()["outline"]["volumes"][0]["children"][1]["title"],
            "Sun"
        );
    }

    #[tokio::test]
    async fn existing_manuscripts_block_single_batch_volume_and_full_renames() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        let path = dir.path().join("outline.yaml");
        let folder = dir.path().join("chapters").join("卷_一");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, DISTINCT).unwrap();
        std::fs::write(folder.join("雨_.md"), "原稿").unwrap();
        std::fs::write(folder.join("空.md"), "").unwrap();
        for (id, title) in [("a", "雪"), ("b", "空"), ("v", "卷三"), ("w", "卷*一")] {
            let result = update_outline_node(
                root.into(),
                id.into(),
                None,
                None,
                Some(title.into()),
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
            assert!(!result.success);
        }
        assert!(
            !commit_patches(root, vec![rename("b", "霞"), rename("a", "风")], true)
                .unwrap()
                .success
        );
        assert!(
            !save_outline(root.into(), DISTINCT.replace("雨?", "霜"))
                .await
                .unwrap()
                .success
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), DISTINCT);
        assert_eq!(
            std::fs::read_to_string(folder.join("雨_.md")).unwrap(),
            "原稿"
        );
        assert_eq!(std::fs::read_to_string(folder.join("空.md")).unwrap(), "");
        assert!(
            commit_patches(root, vec![rename("a", "雨?")], false)
                .unwrap()
                .success
        );
    }

    #[test]
    fn sanitized_title_collisions_are_rejected_per_volume_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("outline.yaml");
        let root = dir.path().to_str().unwrap();
        std::fs::write(&path, DISTINCT).unwrap();
        for patches in [
            vec![rename("a", "Moon")],
            vec![rename("a", "moon")],
            vec![rename("b", "雨*")],
            vec![rename("a", "夜:色"), rename("b", "夜/色")],
            vec![rename("w", "卷|一")],
            vec![rename("v", "..")],
            vec![rename("b", " ")],
        ] {
            assert!(!commit_patches(root, patches, false).unwrap().success);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), DISTINCT);
        }
        // A matching title in a different volume has an independent file.
        assert!(
            commit_patches(root, vec![rename("a", "雪")], true)
                .unwrap()
                .success
        );
    }
}
