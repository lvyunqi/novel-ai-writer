use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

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
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub source_refs: Vec<String>,
    #[serde(default)]
    pub source_hash: String,
    #[serde(default = "default_summary_status")]
    pub status: String,
    #[serde(default)]
    pub stale_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured: Option<StructuredArcSummary>,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct TieredSummaryStore {
    pub summaries: Vec<TieredSummary>,
}

/// 结构化阶段弧摘要。它是写作上下文的机器可读层，`content` 仍保留给旧 UI 和人工阅读。
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct StructuredArcSummary {
    #[serde(default = "default_arc_summary_schema_version")]
    pub schema_version: u8,
    #[serde(default)]
    pub narrative_progress: Vec<String>,
    #[serde(default)]
    pub character_state_changes: Vec<String>,
    #[serde(default)]
    pub unresolved_hooks: Vec<String>,
    #[serde(default)]
    pub resolved_hooks: Vec<String>,
    #[serde(default)]
    pub timeline_and_locations: Vec<String>,
    #[serde(default)]
    pub tonal_continuity: Vec<String>,
    #[serde(default)]
    pub continuity_constraints: Vec<String>,
    #[serde(default)]
    pub parent_merge_notes: Vec<String>,
    #[serde(default)]
    pub next_writing_focus: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SummarySourceMaterial {
    pub reference: String,
    pub title: String,
    pub content: String,
}

fn default_summary_status() -> String {
    "unknown".to_string()
}

fn default_arc_summary_schema_version() -> u8 {
    1
}

fn sanitize_fs_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect()
}

fn parse_structured_arc_summary_value(value: serde_json::Value) -> Option<StructuredArcSummary> {
    let candidate = ["structured", "arc_summary", "summary"]
        .iter()
        .find_map(|key| value.get(key).filter(|item| item.is_object()).cloned())
        .unwrap_or(value);
    let structured = serde_json::from_value::<StructuredArcSummary>(candidate).ok()?;
    if structured.narrative_progress.is_empty()
        && structured.character_state_changes.is_empty()
        && structured.unresolved_hooks.is_empty()
        && structured.resolved_hooks.is_empty()
        && structured.timeline_and_locations.is_empty()
        && structured.tonal_continuity.is_empty()
        && structured.continuity_constraints.is_empty()
        && structured.parent_merge_notes.is_empty()
        && structured.next_writing_focus.is_empty()
    {
        None
    } else {
        Some(structured)
    }
}

fn extract_first_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;

    for (offset, ch) in text[start..].char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        match ch {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let end = start + offset + ch.len_utf8();
                    return Some(&text[start..end]);
                }
            }
            _ => {}
        }
    }
    None
}

/// 从模型输出中提取结构化阶段弧摘要；支持纯 JSON 或 fenced/夹杂文本的 JSON。
pub fn parse_structured_arc_summary(text: &str) -> Option<StructuredArcSummary> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text.trim()) {
        if let Some(structured) = parse_structured_arc_summary_value(value) {
            return Some(structured);
        }
    }

    let json_object = extract_first_json_object(text)?;
    let value = serde_json::from_str::<serde_json::Value>(json_object).ok()?;
    parse_structured_arc_summary_value(value)
}

fn push_markdown_section(lines: &mut Vec<String>, title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    lines.push(format!("## {}", title));
    for item in items {
        lines.push(format!("- {}", item));
    }
    lines.push(String::new());
}

/// 把结构化摘要转换为旧 UI 可读的 Markdown，避免页面和旧流程被 JSON 淹没。
pub fn structured_arc_summary_to_markdown(structured: &StructuredArcSummary) -> String {
    let mut lines = Vec::new();
    push_markdown_section(&mut lines, "核心剧情进展", &structured.narrative_progress);
    push_markdown_section(
        &mut lines,
        "人物状态变化",
        &structured.character_state_changes,
    );
    push_markdown_section(&mut lines, "未闭合伏笔", &structured.unresolved_hooks);
    push_markdown_section(&mut lines, "已闭合伏笔", &structured.resolved_hooks);
    push_markdown_section(
        &mut lines,
        "时间线与地点",
        &structured.timeline_and_locations,
    );
    push_markdown_section(&mut lines, "风格与语气延续", &structured.tonal_continuity);
    push_markdown_section(
        &mut lines,
        "后续连续性约束",
        &structured.continuity_constraints,
    );
    push_markdown_section(&mut lines, "父级合并规则", &structured.parent_merge_notes);
    push_markdown_section(
        &mut lines,
        "下一阶段写作焦点",
        &structured.next_writing_focus,
    );

    let markdown = lines.join("\n").trim().to_string();
    if markdown.is_empty() {
        "## 核心剧情进展\n- 本摘要没有可用的结构化条目。".to_string()
    } else {
        markdown
    }
}

pub fn stable_summary_hash(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("fnv64:{:016x}", hash)
}

fn find_volume_dir(project_path: &str, volume: &str) -> Option<std::path::PathBuf> {
    let chapters_dir = Path::new(project_path).join("chapters");
    let candidates = [volume.to_string(), sanitize_fs_name(volume)];
    for candidate in candidates {
        let path = chapters_dir.join(candidate);
        if path.is_dir() {
            return Some(path);
        }
    }

    let volume_key = sanitize_fs_name(volume);
    let entries = fs::read_dir(chapters_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name == volume || sanitize_fs_name(&name) == volume_key {
            return Some(path);
        }
    }
    None
}

fn source_ref_to_path(project_path: &str, reference: &str) -> Option<std::path::PathBuf> {
    let normalized = reference.replace('\\', "/");
    if normalized.contains("..") {
        return None;
    }
    let mut parts = normalized.split('/').filter(|part| !part.is_empty());
    let volume = parts.next()?;
    let filename = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    Some(
        Path::new(project_path)
            .join("chapters")
            .join(volume)
            .join(filename),
    )
}

pub fn collect_chapter_summary_sources(
    project_path: &str,
    volume: &str,
    start_chapter: usize,
    end_chapter: usize,
) -> Result<Vec<SummarySourceMaterial>, String> {
    let volume_dir =
        find_volume_dir(project_path, volume).ok_or_else(|| "卷目录不存在".to_string())?;
    let volume_name = volume_dir
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    let mut chapter_files: Vec<std::path::PathBuf> = fs::read_dir(&volume_dir)
        .map_err(|e| format!("读取卷目录失败: {}", e))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().map_or(false, |ext| ext == "md"))
        .collect();
    chapter_files.sort();

    let start_idx = (start_chapter.max(1) - 1).min(chapter_files.len());
    let end_idx = end_chapter.min(chapter_files.len());
    if start_idx >= end_idx {
        return Err("章节范围无效".to_string());
    }

    let mut materials = Vec::new();
    for path in chapter_files[start_idx..end_idx].iter() {
        let filename = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let content = fs::read_to_string(path).unwrap_or_default();
        let title = content
            .lines()
            .next()
            .map(|line| line.trim_start_matches('#').trim().to_string())
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| {
                path.file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            });
        materials.push(SummarySourceMaterial {
            reference: format!("{}/{}", volume_name, filename),
            title,
            content,
        });
    }
    Ok(materials)
}

pub fn source_hash_from_materials(materials: &[SummarySourceMaterial]) -> String {
    let mut source = String::new();
    for material in materials {
        source.push_str(&material.reference);
        source.push('\n');
        source.push_str(&stable_summary_hash(&material.content));
        source.push('\n');
    }
    stable_summary_hash(&source)
}

fn source_hash_from_refs(project_path: &str, refs: &[String]) -> Option<String> {
    if refs.is_empty() {
        return None;
    }
    let mut source = String::new();
    for reference in refs {
        let path = source_ref_to_path(project_path, reference)?;
        let content = fs::read_to_string(path).ok()?;
        source.push_str(reference);
        source.push('\n');
        source.push_str(&stable_summary_hash(&content));
        source.push('\n');
    }
    Some(stable_summary_hash(&source))
}

fn source_hash_from_children(store: &[TieredSummary], ids: &[String]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let mut source = String::new();
    for id in ids {
        let summary = store.iter().find(|item| &item.id == id)?;
        source.push_str(id);
        source.push('\n');
        if summary.source_hash.is_empty() {
            source.push_str(&stable_summary_hash(&summary.content));
        } else {
            source.push_str(&summary.source_hash);
        }
        source.push('\n');
        source.push_str(&summary.updated_at);
        source.push('\n');
        source.push_str(&summary.status);
        source.push('\n');
    }
    Some(stable_summary_hash(&source))
}

fn compute_summary_source_hash(
    project_path: &str,
    summary: &TieredSummary,
    snapshot: &[TieredSummary],
) -> Option<String> {
    if summary.tier == 1 {
        let chapter_refs = summary
            .source_refs
            .iter()
            .filter(|reference| !reference.starts_with("summary:"))
            .cloned()
            .collect::<Vec<_>>();
        if !chapter_refs.is_empty() {
            return source_hash_from_refs(project_path, &chapter_refs);
        }
        return collect_chapter_summary_sources(
            project_path,
            &summary.volume,
            summary.start_chapter,
            summary.end_chapter,
        )
        .ok()
        .map(|materials| source_hash_from_materials(&materials));
    }

    if !summary.sub_summary_ids.is_empty() {
        return source_hash_from_children(snapshot, &summary.sub_summary_ids);
    }

    let ids = summary
        .source_refs
        .iter()
        .filter_map(|reference| reference.strip_prefix("summary:"))
        .map(|id| id.to_string())
        .collect::<Vec<_>>();
    source_hash_from_children(snapshot, &ids)
}

pub fn refresh_summary_store_freshness(project_path: &str, store: &mut TieredSummaryStore) -> bool {
    let mut changed = false;
    // 下级摘要变 stale 后，上级摘要需要基于新的下级状态再计算一次。
    for _ in 0..4 {
        let pass_changed = refresh_summary_store_freshness_once(project_path, store);
        changed |= pass_changed;
        if !pass_changed {
            break;
        }
    }

    changed
}

fn refresh_summary_store_freshness_once(
    project_path: &str,
    store: &mut TieredSummaryStore,
) -> bool {
    let snapshot = store.summaries.clone();
    let mut changed = false;
    for summary in &mut store.summaries {
        if summary.source_hash.is_empty()
            && summary.source_refs.is_empty()
            && summary.sub_summary_ids.is_empty()
        {
            let next_status = "unknown".to_string();
            let next_reason =
                Some("摘要缺少来源指纹；建议重新生成以纳入严格过期检测。".to_string());
            if summary.status != next_status || summary.stale_reason != next_reason {
                summary.status = next_status;
                summary.stale_reason = next_reason;
                changed = true;
            }
            continue;
        }

        let computed = compute_summary_source_hash(project_path, summary, &snapshot);
        let (next_status, next_reason) = match computed {
            Some(_) if summary.source_hash.is_empty() => (
                "unknown".to_string(),
                Some("摘要缺少来源指纹；建议重新生成以纳入严格过期检测。".to_string()),
            ),
            Some(current_hash) if current_hash == summary.source_hash => {
                ("fresh".to_string(), None)
            }
            Some(_) => (
                "stale".to_string(),
                Some("来源章节或下级摘要已变化，需要重新生成。".to_string()),
            ),
            None => (
                "missing_source".to_string(),
                Some("无法找到摘要对应的来源章节或下级摘要。".to_string()),
            ),
        };

        if summary.status != next_status || summary.stale_reason != next_reason {
            summary.status = next_status;
            summary.stale_reason = next_reason;
            changed = true;
        }
    }

    changed
}

pub fn upsert_tiered_summary(store: &mut TieredSummaryStore, summary: TieredSummary) -> String {
    if let Some(existing) = store.summaries.iter_mut().find(|item| {
        item.volume == summary.volume
            && item.tier == summary.tier
            && item.start_chapter == summary.start_chapter
            && item.end_chapter == summary.end_chapter
    }) {
        let id = existing.id.clone();
        let created_at = existing.created_at.clone();
        *existing = TieredSummary {
            id: id.clone(),
            created_at,
            ..summary
        };
        id
    } else {
        let id = summary.id.clone();
        store.summaries.push(summary);
        id
    }
}

pub fn read_summary_store(project_path: &str) -> TieredSummaryStore {
    let path = Path::new(project_path)
        .join("summaries")
        .join("tiered_summaries.json");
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
    let mut store = read_summary_store(&project_path);
    if refresh_summary_store_freshness(&project_path, &mut store) {
        let _ = write_summary_store(&project_path, &store);
    }
    Ok(store.summaries)
}

#[tauri::command]
pub async fn read_summary(
    project_path: String,
    summary_id: String,
) -> Result<GenericResult, String> {
    let mut store = read_summary_store(&project_path);
    if refresh_summary_store_freshness(&project_path, &mut store) {
        let _ = write_summary_store(&project_path, &store);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_summary_project() -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "novel-ai-writer-summary-{}",
            stable_summary_hash(&format!("{:?}", std::time::SystemTime::now()))
        ))
    }

    #[test]
    fn parses_structured_arc_summary_from_fenced_json() {
        let raw = r#"模型输出：
```json
{
  "schema_version": 1,
  "narrative_progress": ["沈砚抵达东海之眼并发现父亲信件"],
  "character_state_changes": ["沈砚从被动寻找转为主动追查父亲行踪"],
  "unresolved_hooks": ["龙族玉牌仍未解释真实用途"],
  "resolved_hooks": [],
  "timeline_and_locations": ["石庙暗格位于东海之眼岛内"],
  "tonal_continuity": ["保持探秘、克制紧张和海雾压迫感"],
  "continuity_constraints": ["后续不得让沈砚突然掌握玉牌全部用法"],
  "parent_merge_notes": ["合并父级摘要时保留父亲线索和玉牌伏笔"],
  "next_writing_focus": ["承接追兵逼近和玉牌灼伤后果"]
}
```"#;

        let structured = parse_structured_arc_summary(raw).expect("structured JSON should parse");
        assert_eq!(structured.schema_version, 1);
        assert!(structured.unresolved_hooks[0].contains("玉牌"));

        let markdown = structured_arc_summary_to_markdown(&structured);
        assert!(markdown.contains("## 核心剧情进展"));
        assert!(markdown.contains("后续不得让沈砚突然掌握玉牌全部用法"));
    }

    #[test]
    fn freshness_marks_summary_stale_when_source_changes() {
        let dir = temp_summary_project();
        let volume_dir = dir.join("chapters").join("第一卷");
        fs::create_dir_all(&volume_dir).unwrap();
        fs::write(volume_dir.join("001.md"), "# 第一章\n旧内容").unwrap();

        let materials = collect_chapter_summary_sources(dir.to_str().unwrap(), "第一卷", 1, 1)
            .expect("source should be collected");
        let source_hash = source_hash_from_materials(&materials);
        let mut store = TieredSummaryStore {
            summaries: vec![TieredSummary {
                id: "sum-1".to_string(),
                volume: "第一卷".to_string(),
                tier: 1,
                start_chapter: 1,
                end_chapter: 1,
                title: "第一章阶段简报".to_string(),
                content: "旧摘要".to_string(),
                created_at: "2026-07-06 12:00:00".to_string(),
                sub_summary_ids: Vec::new(),
                updated_at: "2026-07-06 12:00:00".to_string(),
                source_refs: materials
                    .iter()
                    .map(|item| item.reference.clone())
                    .collect(),
                source_hash,
                status: "fresh".to_string(),
                stale_reason: None,
                structured: None,
            }],
        };

        refresh_summary_store_freshness(dir.to_str().unwrap(), &mut store);
        assert_eq!(store.summaries[0].status, "fresh");

        fs::write(volume_dir.join("001.md"), "# 第一章\n新内容").unwrap();
        refresh_summary_store_freshness(dir.to_str().unwrap(), &mut store);
        assert_eq!(store.summaries[0].status, "stale");
        assert!(store.summaries[0].stale_reason.is_some());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn freshness_propagates_stale_child_to_parent_summary() {
        let dir = temp_summary_project();
        let volume_dir = dir.join("chapters").join("Volume_1");
        fs::create_dir_all(&volume_dir).unwrap();
        fs::write(volume_dir.join("001.md"), "# Chapter 1\nold content").unwrap();

        let materials = collect_chapter_summary_sources(dir.to_str().unwrap(), "Volume_1", 1, 1)
            .expect("source should be collected");
        let t1 = TieredSummary {
            id: "t1-1".to_string(),
            volume: "Volume_1".to_string(),
            tier: 1,
            start_chapter: 1,
            end_chapter: 1,
            title: "T1".to_string(),
            content: "old t1".to_string(),
            created_at: "2026-07-06 12:00:00".to_string(),
            sub_summary_ids: Vec::new(),
            updated_at: "2026-07-06 12:00:00".to_string(),
            source_refs: materials
                .iter()
                .map(|item| item.reference.clone())
                .collect(),
            source_hash: source_hash_from_materials(&materials),
            status: "fresh".to_string(),
            stale_reason: None,
            structured: None,
        };
        let mut t2 = TieredSummary {
            id: "t2-1".to_string(),
            volume: "Volume_1".to_string(),
            tier: 2,
            start_chapter: 1,
            end_chapter: 1,
            title: "T2".to_string(),
            content: "old t2".to_string(),
            created_at: "2026-07-06 12:10:00".to_string(),
            sub_summary_ids: vec!["t1-1".to_string()],
            updated_at: "2026-07-06 12:10:00".to_string(),
            source_refs: vec!["summary:t1-1".to_string()],
            source_hash: String::new(),
            status: "fresh".to_string(),
            stale_reason: None,
            structured: None,
        };
        t2.source_hash = source_hash_from_children(&[t1.clone(), t2.clone()], &t2.sub_summary_ids)
            .expect("parent hash should be computed");

        let mut store = TieredSummaryStore {
            summaries: vec![t1, t2],
        };
        refresh_summary_store_freshness(dir.to_str().unwrap(), &mut store);
        assert_eq!(store.summaries[0].status, "fresh");
        assert_eq!(store.summaries[1].status, "fresh");

        fs::write(volume_dir.join("001.md"), "# Chapter 1\nnew content").unwrap();
        refresh_summary_store_freshness(dir.to_str().unwrap(), &mut store);
        assert_eq!(store.summaries[0].status, "stale");
        assert_eq!(store.summaries[1].status, "stale");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn upsert_preserves_id_and_replaces_same_range() {
        let mut store = TieredSummaryStore {
            summaries: vec![TieredSummary {
                id: "old-id".to_string(),
                volume: "第一卷".to_string(),
                tier: 1,
                start_chapter: 1,
                end_chapter: 5,
                title: "旧标题".to_string(),
                content: "旧内容".to_string(),
                created_at: "2026-07-06 12:00:00".to_string(),
                sub_summary_ids: Vec::new(),
                updated_at: String::new(),
                source_refs: Vec::new(),
                source_hash: String::new(),
                status: "unknown".to_string(),
                stale_reason: None,
                structured: None,
            }],
        };

        let id = upsert_tiered_summary(
            &mut store,
            TieredSummary {
                id: "new-id".to_string(),
                volume: "第一卷".to_string(),
                tier: 1,
                start_chapter: 1,
                end_chapter: 5,
                title: "新标题".to_string(),
                content: "新内容".to_string(),
                created_at: "2026-07-06 13:00:00".to_string(),
                sub_summary_ids: Vec::new(),
                updated_at: "2026-07-06 13:00:00".to_string(),
                source_refs: Vec::new(),
                source_hash: String::new(),
                status: "fresh".to_string(),
                stale_reason: None,
                structured: None,
            },
        );

        assert_eq!(id, "old-id");
        assert_eq!(store.summaries.len(), 1);
        assert_eq!(store.summaries[0].title, "新标题");
        assert_eq!(store.summaries[0].created_at, "2026-07-06 12:00:00");
    }
}
