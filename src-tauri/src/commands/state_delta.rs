use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use tauri::Emitter;
use uuid::Uuid;

use super::agent_context::{sanitize_fs_name, ChapterContextRequest};
use super::character_state::{
    read_character_state_file, write_character_state_file, CharacterStateDetail,
    CharacterStateSnapshot, CharacterStatesFile, DeltaStateOrigin,
};
use super::common::GenericResult;
use super::knowledge::{
    apply_confirmed_governance, find_entry_by_name_category, find_entry_for_upsert,
    normalize_knowledge_attributes, read_all_knowledge_entries, write_knowledge_entries,
    KnowledgeEntryData,
};
use super::llm_shared::{
    build_chat_completion_body, build_http_client, emit_llm_debug_log, emit_llm_error,
    normalize_chat_url, LlmDebugConfig, LlmProxyConfig, DEFAULT_LLM_MAX_TOKENS,
};
use super::story_memory::StoryMemory;
use super::story_scope::writing_scope;
use super::summaries::{
    read_summary_store, source_hash_from_materials, stable_summary_hash, write_summary_store,
    SummarySourceMaterial, TieredSummary,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeltaValidationStatus {
    Valid,
    Warning,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DeltaIssueSeverity {
    Warning,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeltaValidationIssue {
    pub code: String,
    pub severity: DeltaIssueSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaCandidate {
    pub category: String,
    pub name: String,
    pub change_type: String,
    pub summary: String,
    #[serde(default)]
    pub before: Option<String>,
    #[serde(default)]
    pub after: Option<String>,
    #[serde(default)]
    pub source_chapter: String,
    #[serde(default)]
    pub known_by: Vec<String>,
    #[serde(default)]
    pub evidence: String,
    #[serde(default)]
    pub confidence: f32,
    #[serde(default = "default_validation_status")]
    pub validation_status: DeltaValidationStatus,
    #[serde(default)]
    pub validation_issues: Vec<DeltaValidationIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaReport {
    pub version: u32,
    pub chapter_ref: String,
    #[serde(default)]
    pub content_hash: Option<String>,
    pub candidates: Vec<StateDeltaCandidate>,
    pub warnings: Vec<String>,
    pub blocked_count: usize,
    pub warning_count: usize,
    pub valid_count: usize,
    pub raw_model_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaApplyItem {
    pub candidate_index: usize,
    pub category: String,
    pub name: String,
    pub action: String,
    #[serde(default)]
    pub entry_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaApplyReport {
    pub version: u32,
    pub chapter_ref: String,
    #[serde(default)]
    pub content_hash: Option<String>,
    pub requested_count: usize,
    pub applied_count: usize,
    pub skipped_count: usize,
    pub created_count: usize,
    pub updated_count: usize,
    pub warning_applied_count: usize,
    pub blocked_count: usize,
    #[serde(default)]
    pub character_state_count: usize,
    #[serde(default)]
    pub character_state_error: Option<String>,
    #[serde(default)]
    pub summary_count: usize,
    #[serde(default)]
    pub summary_error: Option<String>,
    pub applied: Vec<StateDeltaApplyItem>,
    pub skipped: Vec<StateDeltaApplyItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaSyncRecord {
    pub version: u32,
    pub chapter_ref: String,
    pub content_hash: String,
    pub applied_at: String,
    pub applied_count: usize,
    pub selected_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaSyncStatus {
    pub version: u32,
    pub chapter_ref: String,
    pub status: String,
    pub current_hash: String,
    #[serde(default)]
    pub recorded_hash: Option<String>,
    #[serde(default)]
    pub applied_at: Option<String>,
    pub applied_count: usize,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaRollbackReport {
    pub version: u32,
    pub chapter_ref: String,
    pub removed_knowledge_entries: usize,
    pub updated_knowledge_entries: usize,
    pub removed_character_states: usize,
    pub removed_summaries: usize,
    pub removed_sync_records: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StateDeltaSyncStore {
    #[serde(default)]
    records: Vec<StateDeltaSyncRecord>,
}

static STATE_DELTA_APPLY_LOCKS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

struct StateDeltaApplyLockGuard {
    key: String,
}

impl Drop for StateDeltaApplyLockGuard {
    fn drop(&mut self) {
        if let Some(locks) = STATE_DELTA_APPLY_LOCKS.get() {
            if let Ok(mut active) = locks.lock() {
                active.remove(&self.key);
            }
        }
    }
}

/// 各章共用知识库、摘要和同步记录，写入时必须按项目串行。
fn acquire_state_delta_apply_lock(
    project_path: &str,
    _chapter_ref: &str,
) -> Result<StateDeltaApplyLockGuard, String> {
    let key = Path::new(project_path)
        .canonicalize()
        .unwrap_or_else(|_| project_path.into())
        .to_string_lossy()
        .into_owned();
    let locks = STATE_DELTA_APPLY_LOCKS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut active = locks
        .lock()
        .map_err(|_| "状态写入锁已损坏，请重启应用后重试。".to_string())?;
    if !active.insert(key.clone()) {
        return Err("该项目正在写入状态变化，请等待当前操作完成后重试。".to_string());
    }
    Ok(StateDeltaApplyLockGuard { key })
}

fn default_validation_status() -> DeltaValidationStatus {
    DeltaValidationStatus::Valid
}

fn truncate_chars(input: &str, limit: usize) -> String {
    input.chars().take(limit).collect()
}

fn state_delta_content_hash(content: &str) -> String {
    stable_summary_hash(content)
}

pub(super) fn synced_chapters(project_path: &str) -> Vec<StateDeltaSyncRecord> {
    read_state_delta_sync_store(project_path).records
}

fn state_delta_sync_path(project_path: &str) -> std::path::PathBuf {
    Path::new(project_path)
        .join("knowledge")
        .join("state_delta_sync.json")
}

fn read_state_delta_sync_store(project_path: &str) -> StateDeltaSyncStore {
    let path = state_delta_sync_path(project_path);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str::<StateDeltaSyncStore>(&content).ok())
        .unwrap_or_default()
}

fn write_state_delta_sync_store(
    project_path: &str,
    store: &StateDeltaSyncStore,
) -> Result<(), String> {
    let path = state_delta_sync_path(project_path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("创建状态同步目录失败: {}", err))?;
    }
    let json = serde_json::to_string_pretty(store)
        .map_err(|err| format!("序列化状态同步记录失败: {}", err))?;
    std::fs::write(path, json).map_err(|err| format!("写入状态同步记录失败: {}", err))
}

fn upsert_state_delta_sync_record(
    project_path: &str,
    record: StateDeltaSyncRecord,
) -> Result<(), String> {
    let mut store = read_state_delta_sync_store(project_path);
    store
        .records
        .retain(|item| item.chapter_ref != record.chapter_ref);
    store.records.push(record);
    write_state_delta_sync_store(project_path, &store)
}

fn remove_state_delta_sync_record(project_path: &str, chapter_ref: &str) -> Result<usize, String> {
    let mut store = read_state_delta_sync_store(project_path);
    let before = store.records.len();
    store.records.retain(|item| item.chapter_ref != chapter_ref);
    let removed = before.saturating_sub(store.records.len());
    write_state_delta_sync_store(project_path, &store)?;
    Ok(removed)
}

fn latest_state_delta_sync_record<'a>(
    store: &'a StateDeltaSyncStore,
    chapter_ref: &str,
) -> Option<&'a StateDeltaSyncRecord> {
    store
        .records
        .iter()
        .filter(|record| record.chapter_ref == chapter_ref)
        .max_by(|a, b| a.applied_at.cmp(&b.applied_at))
}

fn build_state_delta_sync_status(
    project_path: &str,
    chapter_ref: &str,
    content: &str,
) -> StateDeltaSyncStatus {
    let current_hash = state_delta_content_hash(content);
    let store = read_state_delta_sync_store(project_path);
    if let Some(record) = latest_state_delta_sync_record(&store, chapter_ref) {
        let is_synced = record.content_hash == current_hash;
        StateDeltaSyncStatus {
            version: 1,
            chapter_ref: chapter_ref.to_string(),
            status: if is_synced { "synced" } else { "stale" }.to_string(),
            current_hash,
            recorded_hash: Some(record.content_hash.clone()),
            applied_at: Some(record.applied_at.clone()),
            applied_count: record.applied_count,
            message: if is_synced {
                "正文与已写入状态一致。".to_string()
            } else {
                "正文已不同于上次确认状态写入时的版本，需要重新抽取同步或回滚本章状态。".to_string()
            },
        }
    } else {
        StateDeltaSyncStatus {
            version: 1,
            chapter_ref: chapter_ref.to_string(),
            status: "none".to_string(),
            current_hash,
            recorded_hash: None,
            applied_at: None,
            applied_count: 0,
            message: "本章尚未确认写入状态变化。".to_string(),
        }
    }
}

fn delta_source_matches_chapter(value: &serde_json::Value, chapter_ref: &str) -> bool {
    value
        .get("chapter")
        .and_then(|item| item.as_str())
        .is_some_and(|chapter| chapter == chapter_ref)
        || value
            .get("chapter_ref")
            .and_then(|item| item.as_str())
            .is_some_and(|chapter| chapter == chapter_ref)
        || value
            .get("source_chapter")
            .and_then(|item| item.as_str())
            .is_some_and(|chapter| chapter == chapter_ref)
}

// Older deltas did not mark all auxiliary records. Match those against
// a confirmed change rather than deleting every entry from the same chapter.
fn belongs_to_delta(
    record: &serde_json::Value,
    removed: &[serde_json::Value],
    chapter_ref: &str,
) -> bool {
    if !delta_source_matches_chapter(record, chapter_ref) {
        return false;
    }
    if record["created_by"] == "state_delta_confirmation"
        || record["visibility"] == "confirmed_delta"
    {
        return true;
    }
    removed.iter().any(|delta| {
        (!delta["recorded_at"].is_null()
            && delta["recorded_at"] == record["recorded_at"]
            && !delta["evidence"].is_null()
            && delta["evidence"] == record["evidence"])
            || (!delta["summary"].is_null()
                && delta["summary"] == record["summary"]
                && delta["recorded_at"] == record["recorded_at"])
            || (record["reason"] == "normalized_current_status"
                && delta["change_type"]
                    .as_str()
                    .and_then(super::knowledge::normalize_plot_thread_status)
                    .is_some_and(|s| record["status"] == s))
    })
}

fn latest_delta_source_for_entry(entry: &KnowledgeEntryData) -> Option<&serde_json::Value> {
    entry
        .attributes
        .get("state_delta_history")
        .and_then(|value| value.as_array())
        .and_then(|items| items.last())
}

pub(super) fn restore_entry_from_latest_delta(entry: &mut KnowledgeEntryData) {
    let latest = latest_delta_source_for_entry(entry).cloned();
    if let Some(latest) = latest {
        if let Some(change_type) = latest.get("change_type").and_then(|value| value.as_str()) {
            entry.attributes.insert(
                "last_delta_change_type".to_string(),
                serde_json::json!(change_type),
            );
        }
        if let Some(summary) = latest.get("summary").and_then(|value| value.as_str()) {
            entry
                .attributes
                .insert("last_delta_summary".to_string(), serde_json::json!(summary));
        }
        if let Some(chapter) = latest.get("chapter").and_then(|value| value.as_str()) {
            entry
                .attributes
                .insert("last_delta_chapter".to_string(), serde_json::json!(chapter));
        }
        if let Some(confidence) = latest.get("confidence").and_then(|value| value.as_f64()) {
            entry.attributes.insert(
                "last_delta_confidence".to_string(),
                serde_json::json!(confidence),
            );
        }
        if let Some(before) = latest
            .get("before")
            .cloned()
            .filter(|value| !value.is_null())
        {
            entry.attributes.insert("last_before".to_string(), before);
        } else {
            entry.attributes.remove("last_before");
        }
        if let Some(after) = latest
            .get("after")
            .cloned()
            .filter(|value| !value.is_null())
        {
            entry.attributes.insert("last_after".to_string(), after);
        } else {
            entry.attributes.remove("last_after");
        }

        if entry.category == "plot_thread" {
            if let Some(status) = entry
                .attributes
                .get("status_history")
                .and_then(|value| value.as_array())
                .and_then(|items| items.last())
                .and_then(|item| item.get("status"))
                .and_then(|value| value.as_str())
            {
                entry
                    .attributes
                    .insert("status".to_string(), serde_json::json!(status));
            }
        }
    } else {
        for key in [
            "last_delta_change_type",
            "last_delta_summary",
            "last_delta_chapter",
            "last_delta_confidence",
            "last_before",
            "last_after",
        ] {
            entry.attributes.remove(key);
        }
        if entry.category == "plot_thread" {
            if let Some(status) = entry
                .attributes
                .get("status_history")
                .and_then(|value| value.as_array())
                .and_then(|items| items.last())
                .and_then(|item| item.get("status"))
                .and_then(|value| value.as_str())
            {
                entry
                    .attributes
                    .insert("status".to_string(), serde_json::json!(status));
            } else {
                entry.attributes.remove("status");
            }
        }
    }
}

fn rollback_knowledge_entries_for_chapter(
    entries: &mut Vec<KnowledgeEntryData>,
    chapter_ref: &str,
) -> (usize, usize) {
    let mut removed_entries = 0;
    let mut updated_entries = 0;
    let mut kept = Vec::with_capacity(entries.len());

    for mut entry in entries.drain(..) {
        let removed: Vec<_> = entry
            .attributes
            .get("state_delta_history")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter(|v| delta_source_matches_chapter(v, chapter_ref))
            .cloned()
            .collect();
        if removed.is_empty() {
            kept.push(entry);
            continue;
        }
        for source in &removed {
            if let Some(summary) = source["summary"].as_str() {
                entry.description = entry
                    .description
                    .replace(&format!("；{chapter_ref}：{summary}"), "");
            }
        }
        let keep = |v: &serde_json::Value| !belongs_to_delta(v, &removed, chapter_ref);
        entry.source_refs.retain(keep);
        for key in ["source_refs", "events", "clues", "status_history"] {
            if let Some(records) = entry.attributes.get_mut(key).and_then(|v| v.as_array_mut()) {
                records.retain(keep);
            }
        }
        if let Some(records) = entry
            .attributes
            .get_mut("state_delta_history")
            .and_then(|v| v.as_array_mut())
        {
            records.retain(|v| !delta_source_matches_chapter(v, chapter_ref));
        }
        let created_by_delta = entry
            .attributes
            .get("created_by")
            .and_then(|value| value.as_str())
            == Some("state_delta_confirmation");
        let history_empty = entry
            .attributes
            .get("state_delta_history")
            .and_then(|value| value.as_array())
            .map(|items| items.is_empty())
            .unwrap_or(true);
        let first_seen_here = entry.first_appearance == chapter_ref;

        if created_by_delta && history_empty && entry.source_refs.is_empty() {
            removed_entries += 1;
            continue;
        }

        if first_seen_here && created_by_delta {
            if let Some(first) = entry
                .attributes
                .get("state_delta_history")
                .and_then(|v| v.as_array())
                .and_then(|items| items.first())
            {
                entry.first_appearance = first["chapter"].as_str().unwrap_or_default().to_owned();
                entry.description = first["summary"].as_str().unwrap_or_default().to_owned();
            }
        }
        restore_entry_from_latest_delta(&mut entry);
        updated_entries += 1;
        kept.push(entry);
    }

    *entries = kept;
    (removed_entries, updated_entries)
}

/// Before delta_origins, each confirmation replaced the whole snapshot with
/// the last change. Only undo that exact record, never infer from name alone.
fn legacy_delta_snapshots(
    entries: &[KnowledgeEntryData],
    chapter_ref: &str,
) -> Vec<CharacterStateSnapshot> {
    entries
        .iter()
        .filter(|entry| entry.category == "character")
        .filter_map(|entry| {
            let item = entry
                .attributes
                .get("state_delta_history")?
                .as_array()?
                .iter()
                .rev()
                .find(|item| delta_source_matches_chapter(item, chapter_ref))?;
            if item.get("known_by").is_some() {
                return None;
            }
            let change = item["change_type"].as_str()?;
            let after = item["after"].as_str();
            let summary = item["summary"].as_str()?;
            let evidence = item["evidence"].as_str()?;
            let recorded = item["recorded_at"]
                .as_str()
                .filter(|value| !value.is_empty())?;
            let mut snapshot = CharacterStateDetail::default();
            if change == "moved" {
                snapshot.location = after.unwrap_or_default().to_owned();
            }
            if matches!(change, "advanced" | "updated" | "revealed") {
                snapshot.current_goals.push(summary.to_owned());
            }
            if change == "revealed" {
                snapshot.secrets_known.push(
                    after
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{summary}：{evidence}")),
                );
            }
            Some(CharacterStateSnapshot {
                character_id: entry.id.clone(),
                character_name: entry.name.clone(),
                chapter_ref: chapter_ref.to_owned(),
                snapshot,
                created_at: recorded.to_owned(),
            })
        })
        .collect()
}

fn undo_chapter_states(
    file: &mut CharacterStatesFile,
    chapter_ref: &str,
    legacy: &[CharacterStateSnapshot],
) -> usize {
    let count = file.states.len();
    file.states.retain(|s| !legacy.contains(s));
    let mut restored = count - file.states.len();
    file.delta_origins.retain(|origin| {
        if origin.applied.chapter_ref != chapter_ref {
            return true;
        }
        // Never replace a subsequent author edit, including edits made directly in YAML.
        if let Some(index) = file
            .states
            .iter()
            .position(|state| state == &origin.applied)
        {
            if let Some(before) = &origin.before {
                file.states[index] = before.clone();
            } else {
                file.states.remove(index);
            }
            restored += 1;
        }
        false
    });
    restored
}

fn rollback_character_states_for_chapter(
    project_path: &str,
    chapter_ref: &str,
    legacy: &[CharacterStateSnapshot],
) -> Result<usize, String> {
    let mut file = read_character_state_file(project_path)?;
    let restored = undo_chapter_states(&mut file, chapter_ref, legacy);
    if restored > 0 {
        write_character_state_file(project_path, &file)?;
    }
    Ok(restored)
}

fn rollback_summaries_for_chapter(project_path: &str, chapter_ref: &str) -> Result<usize, String> {
    let mut store = read_summary_store(project_path);
    let target_id = format!("state-delta-{}", stable_summary_id(chapter_ref));
    let before = store.summaries.len();
    store.summaries.retain(|summary| summary.id != target_id);
    let removed = before.saturating_sub(store.summaries.len());
    if removed > 0 {
        write_summary_store(project_path, &store)?;
    }
    Ok(removed)
}

#[tauri::command]
pub async fn check_state_delta_sync(
    project_path: String,
    volume_title: String,
    chapter_title: String,
    content: String,
) -> Result<GenericResult, String> {
    let chapter_ref = format!("{} - {}", volume_title, chapter_title);
    let status = build_state_delta_sync_status(&project_path, &chapter_ref, &content);
    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&status).unwrap_or_default()),
        error: None,
    })
}

/// 用户回滚正文后，可按章撤销本章确认过的状态 delta，避免旧正文污染长期记忆。
#[tauri::command]
pub async fn rollback_state_delta_for_chapter(
    project_path: String,
    volume_title: String,
    chapter_title: String,
) -> Result<GenericResult, String> {
    let chapter_ref = format!("{} - {}", volume_title, chapter_title);
    let _apply_lock = match acquire_state_delta_apply_lock(&project_path, &chapter_ref) {
        Ok(guard) => guard,
        Err(err) => {
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(err),
            });
        }
    };

    let mut warnings = Vec::new();
    let mut entries = read_all_knowledge_entries(&project_path);
    let legacy = legacy_delta_snapshots(&entries, &chapter_ref);
    let (removed_knowledge_entries, updated_knowledge_entries) =
        rollback_knowledge_entries_for_chapter(&mut entries, &chapter_ref);
    if removed_knowledge_entries > 0 || updated_knowledge_entries > 0 {
        write_knowledge_entries(&project_path, &entries)?;
    }

    let removed_character_states =
        rollback_character_states_for_chapter(&project_path, &chapter_ref, &legacy)?;
    let removed_summaries = rollback_summaries_for_chapter(&project_path, &chapter_ref)?;
    let removed_sync_records = remove_state_delta_sync_record(&project_path, &chapter_ref)?;

    let total_removed = removed_knowledge_entries
        + updated_knowledge_entries
        + removed_character_states
        + removed_summaries
        + removed_sync_records;
    if total_removed == 0 {
        warnings.push("未找到本章已确认写入的状态记录，可能已经回滚过或从未写入。".to_string());
    }

    let report = StateDeltaRollbackReport {
        version: 1,
        chapter_ref,
        removed_knowledge_entries,
        updated_knowledge_entries,
        removed_character_states,
        removed_summaries,
        removed_sync_records,
        warnings,
    };

    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&report).unwrap_or_default()),
        error: None,
    })
}

fn allowed_categories() -> &'static [&'static str] {
    &[
        "character",
        "relationship",
        "location",
        "item",
        "plot_thread",
        "timeline",
        "faction",
    ]
}

fn allowed_change_types() -> &'static [&'static str] {
    &[
        "created",
        "updated",
        "moved",
        "revealed",
        "hinted",
        "planted",
        "advanced",
        "partially_resolved",
        "resolved",
        "abandoned",
        "invalidated",
        "regressed",
    ]
}

fn make_delta_issue(
    code: &str,
    severity: DeltaIssueSeverity,
    message: &str,
) -> DeltaValidationIssue {
    DeltaValidationIssue {
        code: code.to_string(),
        severity,
        message: message.to_string(),
    }
}

/// 写入前校验用的轻量索引，只保存消歧和状态机判断所需字段。
#[derive(Debug, Default)]
struct KnowledgeValidationIndex {
    by_name: std::collections::HashMap<String, Vec<(String, String)>>,
    aliases: std::collections::HashMap<String, Vec<String>>,
    plot_thread_status: std::collections::HashMap<String, String>,
    timeline_event_count: usize,
}

fn normalize_key(input: &str) -> String {
    input
        .chars()
        .filter(|ch| {
            !ch.is_whitespace()
                && !matches!(
                    ch,
                    '《' | '》' | '“' | '”' | '"' | '\'' | '，' | ',' | '。' | '.'
                )
        })
        .collect::<String>()
        .to_lowercase()
}

fn collect_string_array(value: Option<&serde_json::Value>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .filter_map(|item| item.as_str().map(|text| text.trim().to_string()))
            .filter(|text| !text.is_empty())
            .collect();
    }
    if let Some(text) = value.as_str() {
        return text
            .split(|ch| matches!(ch, ',' | '，' | '/' | '、' | ';' | '；'))
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(ToOwned::to_owned)
            .collect();
    }
    Vec::new()
}

fn build_validation_index(entries: &[KnowledgeEntryData]) -> KnowledgeValidationIndex {
    let mut index = KnowledgeValidationIndex::default();
    for entry in entries {
        let name_key = normalize_key(&entry.name);
        if !name_key.is_empty() {
            index
                .by_name
                .entry(name_key.clone())
                .or_default()
                .push((entry.category.clone(), entry.id.clone()));
        }

        let aliases = collect_string_array(entry.attributes.get("aliases"))
            .into_iter()
            .chain(collect_string_array(entry.attributes.get("alias")))
            .chain(collect_string_array(entry.attributes.get("nicknames")))
            .chain(collect_string_array(entry.attributes.get("also_known_as")))
            .chain(collect_string_array(entry.attributes.get("别名")))
            .collect::<Vec<_>>();
        for alias in aliases {
            let alias_key = normalize_key(&alias);
            if !alias_key.is_empty() {
                index
                    .aliases
                    .entry(alias_key)
                    .or_default()
                    .push(entry.name.clone());
            }
        }

        if entry.category == "plot_thread" && !name_key.is_empty() {
            if let Some(status) = entry
                .attributes
                .get("status")
                .and_then(|value| value.as_str())
            {
                index
                    .plot_thread_status
                    .insert(name_key, status.trim().to_string());
            }
        }

        if entry.category == "timeline" {
            if let Some(events) = entry
                .attributes
                .get("events")
                .and_then(|value| value.as_array())
            {
                index.timeline_event_count += events.len();
            } else {
                index.timeline_event_count += 1;
            }
        }
    }
    index
}

fn build_existing_state_context(
    entries: &[KnowledgeEntryData],
    states: &[CharacterStateSnapshot],
) -> String {
    let mut lines = Vec::new();

    if entries.is_empty() {
        lines.push("知识库暂无条目。".to_string());
    } else {
        lines.push("已有知识库摘要：".to_string());
        for entry in entries.iter().take(80) {
            lines.push(format!(
                "- [{}] {}: {}",
                entry.category,
                entry.name,
                truncate_chars(&entry.description, 180)
            ));
        }
    }

    if states.is_empty() {
        lines.push("人物状态暂无快照。".to_string());
    } else {
        lines.push("最近人物状态：".to_string());
        for state in states.iter().rev().take(80) {
            lines.push(format!(
                "- {} @ {}: 情绪={}, 身体={}, 实力={}, 位置={}, 目标={}",
                state.character_name,
                state.chapter_ref,
                state.snapshot.emotional_state,
                state.snapshot.physical_state,
                state.snapshot.power_level,
                state.snapshot.location,
                state.snapshot.current_goals.join("、")
            ));
        }
    }

    lines.join("\n")
}

fn normalize_candidate(
    mut candidate: StateDeltaCandidate,
    chapter_ref: &str,
) -> StateDeltaCandidate {
    candidate.category = candidate.category.trim().to_string();
    candidate.name = candidate.name.trim().to_string();
    candidate.change_type = candidate.change_type.trim().to_string();
    candidate.summary = candidate.summary.trim().to_string();
    candidate.evidence = candidate.evidence.trim().to_string();
    candidate.known_by = candidate
        .known_by
        .iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    candidate.known_by.sort();
    candidate.known_by.dedup();
    if candidate.source_chapter.trim().is_empty() {
        candidate.source_chapter = chapter_ref.to_string();
    }
    if candidate.confidence <= 0.0 {
        candidate.confidence = 0.5;
    }
    candidate.confidence = candidate.confidence.clamp(0.0, 1.0);
    candidate.validation_status = DeltaValidationStatus::Valid;
    candidate.validation_issues.clear();
    candidate
}

fn validate_candidate(candidate: &mut StateDeltaCandidate, chapter_ref: &str) {
    if candidate.category.is_empty() {
        candidate.validation_issues.push(make_delta_issue(
            "missing_category",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少 category。",
        ));
    } else if !allowed_categories().contains(&candidate.category.as_str()) {
        candidate.validation_issues.push(make_delta_issue(
            "unknown_category",
            DeltaIssueSeverity::Blocked,
            "候选变化 category 不在允许列表中。",
        ));
    }

    if candidate.change_type.is_empty() {
        candidate.validation_issues.push(make_delta_issue(
            "missing_change_type",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少 change_type。",
        ));
    } else if !allowed_change_types().contains(&candidate.change_type.as_str()) {
        candidate.validation_issues.push(make_delta_issue(
            "unknown_change_type",
            DeltaIssueSeverity::Blocked,
            "候选变化 change_type 不在允许列表中。",
        ));
    }

    if candidate.name.is_empty() {
        candidate.validation_issues.push(make_delta_issue(
            "missing_name",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少实体或事件名。",
        ));
    }
    if candidate.summary.is_empty() {
        candidate.validation_issues.push(make_delta_issue(
            "missing_summary",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少摘要。",
        ));
    }
    if candidate.source_chapter.trim().is_empty() {
        candidate.validation_issues.push(make_delta_issue(
            "missing_source_chapter",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少来源章节。",
        ));
    } else if candidate.source_chapter != chapter_ref {
        candidate.validation_issues.push(make_delta_issue(
            "source_chapter_mismatch",
            DeltaIssueSeverity::Blocked,
            "候选变化来源章节与当前章节不一致。",
        ));
    }
    if candidate.evidence.chars().count() < 4 {
        candidate.validation_issues.push(make_delta_issue(
            "missing_evidence",
            DeltaIssueSeverity::Blocked,
            "候选变化缺少有效原文证据。",
        ));
    }
    if candidate.confidence < 0.35 {
        candidate.validation_issues.push(make_delta_issue(
            "low_confidence",
            DeltaIssueSeverity::Warning,
            "候选变化置信度偏低，需人工确认。",
        ));
    }

    candidate.validation_status = if candidate
        .validation_issues
        .iter()
        .any(|issue| issue.severity == DeltaIssueSeverity::Blocked)
    {
        DeltaValidationStatus::Blocked
    } else if candidate.validation_issues.is_empty() {
        DeltaValidationStatus::Valid
    } else {
        DeltaValidationStatus::Warning
    };
}

fn plot_thread_transition_allowed(previous: &str, change_type: &str) -> bool {
    let previous = previous.trim().to_lowercase();
    if matches!(change_type, "abandoned" | "invalidated") {
        return previous != "resolved";
    }
    match previous.as_str() {
        "resolved" => matches!(change_type, "updated"),
        "partially_resolved" => matches!(
            change_type,
            "advanced" | "partially_resolved" | "resolved" | "updated"
        ),
        "active" => matches!(
            change_type,
            "hinted" | "advanced" | "revealed" | "partially_resolved" | "resolved" | "updated"
        ),
        "hinted" | "planted" => matches!(
            change_type,
            "hinted" | "advanced" | "revealed" | "partially_resolved" | "resolved" | "updated"
        ),
        "abandoned" => matches!(change_type, "updated" | "abandoned"),
        _ => true,
    }
}

fn apply_knowledge_validation(
    candidate: &mut StateDeltaCandidate,
    index: &KnowledgeValidationIndex,
) {
    let name_key = normalize_key(&candidate.name);
    if name_key.is_empty() {
        return;
    }

    if let Some(matches) = index.by_name.get(&name_key) {
        let same_category = matches
            .iter()
            .any(|(category, _)| category == &candidate.category);
        let categories = matches
            .iter()
            .map(|(category, _)| category.as_str())
            .collect::<std::collections::HashSet<_>>();

        if !same_category && !matches.is_empty() {
            candidate.validation_issues.push(make_delta_issue(
                "same_name_different_category",
                DeltaIssueSeverity::Warning,
                "知识库中存在同名但不同类别的条目，需确认是否同一实体。",
            ));
        }

        if categories.len() > 1 {
            candidate.validation_issues.push(make_delta_issue(
                "same_name_multi_category",
                DeltaIssueSeverity::Warning,
                "知识库中同名条目跨多个类别出现，写入前需要人工消歧。",
            ));
        }

        if matches.len() > 1 {
            candidate.validation_issues.push(make_delta_issue(
                "same_name_multiple_entries",
                DeltaIssueSeverity::Warning,
                "知识库中存在多个同名条目，写入前需要确认目标实体。",
            ));
        }
    }

    if let Some(alias_targets) = index.aliases.get(&name_key) {
        if !alias_targets
            .iter()
            .any(|target| normalize_key(target) == name_key)
        {
            candidate.validation_issues.push(make_delta_issue(
                "alias_match",
                DeltaIssueSeverity::Warning,
                "候选名称命中已有别名，写入前应合并到对应实体。",
            ));
        }
    }

    if candidate.category == "timeline"
        && index.timeline_event_count > 0
        && candidate
            .before
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .is_empty()
    {
        candidate.validation_issues.push(make_delta_issue(
            "timeline_order_needs_review",
            DeltaIssueSeverity::Warning,
            "已有时间线事件存在，但候选缺少变化前/排序线索，需确认顺序。",
        ));
    }

    if candidate.category == "plot_thread" {
        if let Some(previous_status) = index.plot_thread_status.get(&name_key) {
            if !plot_thread_transition_allowed(previous_status, &candidate.change_type) {
                candidate.validation_issues.push(make_delta_issue(
                    "plot_thread_transition_review",
                    DeltaIssueSeverity::Warning,
                    "候选伏笔变化可能与现有伏笔状态机不匹配。",
                ));
            }
        }
    }

    if candidate.validation_status != DeltaValidationStatus::Blocked
        && candidate
            .validation_issues
            .iter()
            .any(|issue| issue.severity == DeltaIssueSeverity::Warning)
    {
        candidate.validation_status = DeltaValidationStatus::Warning;
    }
}

fn mark_duplicate_candidates(candidates: &mut [StateDeltaCandidate]) {
    use std::collections::HashMap;

    let mut seen: HashMap<String, usize> = HashMap::new();
    for idx in 0..candidates.len() {
        let key = format!(
            "{}::{}::{}::{}",
            candidates[idx].category,
            candidates[idx].name,
            candidates[idx].change_type,
            candidates[idx].summary
        )
        .to_lowercase();
        if let Some(first_idx) = seen.get(&key).copied() {
            candidates[idx].validation_issues.push(make_delta_issue(
                "duplicate_candidate",
                DeltaIssueSeverity::Warning,
                "候选变化疑似重复。",
            ));
            candidates[first_idx]
                .validation_issues
                .push(make_delta_issue(
                    "duplicate_candidate",
                    DeltaIssueSeverity::Warning,
                    "候选变化疑似重复。",
                ));
        } else {
            seen.insert(key, idx);
        }
    }

    for candidate in candidates {
        if candidate.validation_status != DeltaValidationStatus::Blocked
            && candidate
                .validation_issues
                .iter()
                .any(|issue| issue.severity == DeltaIssueSeverity::Warning)
        {
            candidate.validation_status = DeltaValidationStatus::Warning;
        }
    }
}

fn parse_state_delta_report(
    raw: &str,
    chapter_ref: &str,
    validation_index: Option<&KnowledgeValidationIndex>,
) -> StateDeltaReport {
    let clean = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let mut warnings = Vec::new();
    let parsed = serde_json::from_str::<serde_json::Value>(clean);
    let mut candidates = Vec::new();

    match parsed {
        Ok(value) => {
            if let Some(items) = value.get("candidates").and_then(|v| v.as_array()) {
                for item in items {
                    match serde_json::from_value::<StateDeltaCandidate>(item.clone()) {
                        Ok(candidate) => {
                            let mut candidate = normalize_candidate(candidate, chapter_ref);
                            validate_candidate(&mut candidate, chapter_ref);
                            if let Some(index) = validation_index {
                                apply_knowledge_validation(&mut candidate, index);
                            }
                            candidates.push(candidate);
                        }
                        Err(err) => warnings.push(format!("跳过无法解析的候选变化: {}", err)),
                    }
                }
            } else {
                warnings.push("模型输出缺少 candidates 数组。".to_string());
            }

            if let Some(model_warnings) = value.get("warnings").and_then(|v| v.as_array()) {
                for warning in model_warnings {
                    if let Some(text) = warning.as_str() {
                        warnings.push(text.to_string());
                    }
                }
            }
        }
        Err(err) => warnings.push(format!("模型输出不是合法 JSON: {}", err)),
    }

    mark_duplicate_candidates(&mut candidates);
    let blocked_count = candidates
        .iter()
        .filter(|candidate| candidate.validation_status == DeltaValidationStatus::Blocked)
        .count();
    let warning_count = candidates
        .iter()
        .filter(|candidate| candidate.validation_status == DeltaValidationStatus::Warning)
        .count();
    let valid_count = candidates
        .iter()
        .filter(|candidate| candidate.validation_status == DeltaValidationStatus::Valid)
        .count();

    StateDeltaReport {
        version: 1,
        chapter_ref: chapter_ref.to_string(),
        content_hash: None,
        candidates,
        warnings,
        blocked_count,
        warning_count,
        valid_count,
        raw_model_text: raw.to_string(),
    }
}

fn normalize_optional_text(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

fn append_json_array(
    attributes: &mut HashMap<String, serde_json::Value>,
    key: &str,
    value: serde_json::Value,
) {
    if let Some(existing) = attributes.get_mut(key) {
        if let Some(items) = existing.as_array_mut() {
            items.push(value);
            return;
        }
    }
    attributes.insert(key.to_string(), serde_json::json!([value]));
}

fn merge_delta_description(entry: &mut KnowledgeEntryData, candidate: &StateDeltaCandidate) {
    if entry.description.trim().is_empty() {
        entry.description = candidate.summary.clone();
        return;
    }

    if entry.description.contains(&candidate.summary) {
        return;
    }

    let addition = format!("；{}：{}", candidate.source_chapter, candidate.summary);
    if entry.description.chars().count() + addition.chars().count() <= 1600 {
        entry.description.push_str(&addition);
    }
}

fn status_from_plot_thread_change(candidate: &StateDeltaCandidate) -> Option<&'static str> {
    match candidate.change_type.as_str() {
        "created" | "planted" => Some("planted"),
        "hinted" => Some("hinted"),
        "advanced" | "updated" | "regressed" => Some("active"),
        "revealed" | "partially_resolved" => Some("partially_resolved"),
        "resolved" => Some("resolved"),
        "abandoned" | "invalidated" => Some("abandoned"),
        _ => None,
    }
}

fn main_timeline_name() -> &'static str {
    "主线时间轴"
}

fn make_delta_source(candidate: &StateDeltaCandidate, now: &str) -> serde_json::Value {
    serde_json::json!({
        "chapter": candidate.source_chapter,
        "name": candidate.name,
        "evidence": candidate.evidence,
        "confidence": candidate.confidence,
        "change_type": candidate.change_type,
        "known_by": candidate.known_by,
        "summary": candidate.summary,
        "before": normalize_optional_text(&candidate.before),
        "after": normalize_optional_text(&candidate.after),
        "recorded_at": now,
        "visibility": "confirmed",
    })
}

fn mark_delta_source(entry: &mut KnowledgeEntryData) {
    if let Some(record) = entry.source_refs.last_mut() {
        record["created_by"] = serde_json::json!("state_delta_confirmation");
        entry
            .attributes
            .insert("source_refs".into(), serde_json::json!(entry.source_refs));
    }
}

fn build_delta_attributes(
    candidate: &StateDeltaCandidate,
    now: &str,
) -> HashMap<String, serde_json::Value> {
    let mut attributes = HashMap::new();
    attributes.insert("fact_status".to_string(), serde_json::json!("confirmed"));
    attributes.insert(
        "last_delta_change_type".to_string(),
        serde_json::json!(candidate.change_type),
    );
    attributes.insert(
        "last_delta_summary".to_string(),
        serde_json::json!(candidate.summary),
    );
    attributes.insert(
        "last_delta_chapter".to_string(),
        serde_json::json!(candidate.source_chapter),
    );
    attributes.insert(
        "last_delta_confidence".to_string(),
        serde_json::json!(candidate.confidence),
    );
    if let Some(before) = normalize_optional_text(&candidate.before) {
        attributes.insert("last_before".to_string(), serde_json::json!(before));
    }
    if let Some(after) = normalize_optional_text(&candidate.after) {
        attributes.insert("last_after".to_string(), serde_json::json!(after));
    }

    let source = make_delta_source(candidate, now);
    attributes.insert(
        "source_refs".to_string(),
        serde_json::json!([source.clone()]),
    );
    attributes.insert(
        "state_delta_history".to_string(),
        serde_json::json!([source]),
    );

    if candidate.category == "timeline" {
        attributes.insert(
            "events".to_string(),
            serde_json::json!([{
                "name": candidate.name,
                "summary": candidate.summary,
                "chapter_ref": candidate.source_chapter,
                "created_by": "state_delta_confirmation",
                "evidence": candidate.evidence,
                "before": normalize_optional_text(&candidate.before),
                "after": normalize_optional_text(&candidate.after),
                "confidence": candidate.confidence,
                "recorded_at": now,
            }]),
        );
    }

    if candidate.category == "plot_thread" {
        if let Some(status) = status_from_plot_thread_change(candidate) {
            attributes.insert("status".to_string(), serde_json::json!(status));
        }
        attributes.insert(
            "clues".to_string(),
            serde_json::json!([{
                "chapter": candidate.source_chapter,
                "type": candidate.change_type,
                "content": candidate.summary,
                "evidence": candidate.evidence,
                "visibility": "confirmed_delta",
            }]),
        );
    }

    attributes
}

fn apply_candidate_to_entries(
    entries: &mut Vec<KnowledgeEntryData>,
    candidate: &StateDeltaCandidate,
    now: &str,
) -> StateDeltaApplyItem {
    let mut incoming = build_delta_attributes(candidate, now);

    let target_idx = if candidate.category == "timeline" {
        find_entry_by_name_category(entries, main_timeline_name(), "timeline")
            .or_else(|| find_entry_by_name_category(entries, &candidate.name, &candidate.category))
    } else {
        find_entry_for_upsert(entries, &candidate.name, &candidate.category, &incoming)
    };

    if let Some(idx) = target_idx {
        // A report may be confirmed in batches or retried after an interrupted
        // request. Ignore timestamps and source coordinates when matching it.
        let source = make_delta_source(candidate, now);
        let duplicate = entries[idx]
            .attributes
            .get("state_delta_history")
            .and_then(|history| history.as_array())
            .is_some_and(|history| {
                history.iter().any(|old| {
                    [
                        "chapter",
                        "name",
                        "change_type",
                        "summary",
                        "evidence",
                        "before",
                        "after",
                        "known_by",
                    ]
                    .iter()
                    .all(|key| old[*key] == source[*key])
                })
            });
        if duplicate {
            return StateDeltaApplyItem {
                candidate_index: 0,
                category: candidate.category.clone(),
                name: candidate.name.clone(),
                action: "already_applied".into(),
                entry_id: Some(entries[idx].id.clone()),
                message: "该变化已确认，无需重复写入。".into(),
            };
        }
        let matched_by_alias =
            candidate.category != "timeline" && entries[idx].name != candidate.name;
        append_json_array(&mut entries[idx].attributes, "state_delta_history", source);
        apply_confirmed_governance(
            &mut entries[idx],
            &candidate.source_chapter,
            &candidate.evidence,
            candidate.confidence,
            now,
        );
        mark_delta_source(&mut entries[idx]);
        entries[idx]
            .attributes
            .insert("fact_status".to_string(), serde_json::json!("confirmed"));
        entries[idx].attributes.insert(
            "last_delta_change_type".to_string(),
            serde_json::json!(candidate.change_type),
        );
        entries[idx].attributes.insert(
            "last_delta_summary".to_string(),
            serde_json::json!(candidate.summary),
        );
        entries[idx].attributes.insert(
            "last_delta_chapter".to_string(),
            serde_json::json!(candidate.source_chapter),
        );
        entries[idx].attributes.insert(
            "last_delta_confidence".to_string(),
            serde_json::json!(candidate.confidence),
        );
        if let Some(before) = normalize_optional_text(&candidate.before) {
            entries[idx]
                .attributes
                .insert("last_before".to_string(), serde_json::json!(before));
        }
        if let Some(after) = normalize_optional_text(&candidate.after) {
            entries[idx]
                .attributes
                .insert("last_after".to_string(), serde_json::json!(after));
        }

        if candidate.category == "timeline" {
            entries[idx]
                .attributes
                .insert("timeline_type".to_string(), serde_json::json!("main"));
            append_json_array(
                &mut entries[idx].attributes,
                "events",
                serde_json::json!({
                    "name": candidate.name,
                    "summary": candidate.summary,
                    "chapter_ref": candidate.source_chapter,
                "created_by": "state_delta_confirmation",
                    "evidence": candidate.evidence,
                    "before": normalize_optional_text(&candidate.before),
                    "after": normalize_optional_text(&candidate.after),
                    "confidence": candidate.confidence,
                    "recorded_at": now,
                }),
            );
        }

        if candidate.category == "plot_thread" {
            let old_status = entries[idx]
                .attributes
                .get("status")
                .and_then(|status| status.as_str());
            let transition = status_from_plot_thread_change(candidate).filter(|_| {
                candidate.change_type != "updated"
                    || !matches!(old_status, Some("resolved" | "abandoned"))
            });
            if let Some(status) = transition {
                entries[idx]
                    .attributes
                    .insert("status".to_string(), serde_json::json!(status));
                append_json_array(
                    &mut entries[idx].attributes,
                    "status_history",
                    serde_json::json!({
                        "chapter": candidate.source_chapter,
                        "status": status,
                        "created_by": "state_delta_confirmation",
                        "change_type": candidate.change_type,
                        "evidence": candidate.evidence,
                        "recorded_at": now,
                    }),
                );
            }
            let status_after = entries[idx].attributes.get("status").cloned();
            append_json_array(
                &mut entries[idx].attributes,
                "clues",
                serde_json::json!({
                    "chapter": candidate.source_chapter,
                    "type": candidate.change_type,
                    "content": candidate.summary,
                    "evidence": candidate.evidence,
                    "visibility": "confirmed_delta",
                    "status_after": status_after,
                }),
            );
        }

        merge_delta_description(&mut entries[idx], candidate);
        entries[idx].last_updated = now.to_string();
        let category = entries[idx].category.clone();
        let name = entries[idx].name.clone();
        normalize_knowledge_attributes(&category, &name, &mut entries[idx].attributes);
        return StateDeltaApplyItem {
            candidate_index: 0,
            category: candidate.category.clone(),
            name: candidate.name.clone(),
            action: "updated".to_string(),
            entry_id: Some(entries[idx].id.clone()),
            message: if candidate.category == "timeline" {
                "已写入主线时间轴事件。".to_string()
            } else if matched_by_alias {
                format!("已按别名合并到「{}」。", entries[idx].name)
            } else {
                "已更新已有知识条目。".to_string()
            },
        };
    }

    let entry_name = if candidate.category == "timeline" {
        main_timeline_name().to_string()
    } else {
        candidate.name.clone()
    };
    let entry_description = if candidate.category == "timeline" {
        "故事主线的时间推进记录".to_string()
    } else {
        candidate.summary.clone()
    };
    let mut new_entry = KnowledgeEntryData {
        id: Uuid::new_v4().to_string(),
        category: candidate.category.clone(),
        name: entry_name,
        description: entry_description,
        attributes: {
            incoming.insert(
                "created_by".to_string(),
                serde_json::json!("state_delta_confirmation"),
            );
            incoming
        },
        source_refs: Vec::new(),
        confidence: candidate.confidence,
        status: "confirmed".to_string(),
        first_appearance: candidate.source_chapter.clone(),
        last_updated: now.to_string(),
        related_entries: Vec::new(),
    };
    apply_confirmed_governance(
        &mut new_entry,
        &candidate.source_chapter,
        &candidate.evidence,
        candidate.confidence,
        now,
    );
    mark_delta_source(&mut new_entry);
    normalize_knowledge_attributes(
        &new_entry.category,
        &new_entry.name,
        &mut new_entry.attributes,
    );
    let entry_id = new_entry.id.clone();
    entries.push(new_entry);

    StateDeltaApplyItem {
        candidate_index: 0,
        category: candidate.category.clone(),
        name: candidate.name.clone(),
        action: "created".to_string(),
        entry_id: Some(entry_id),
        message: "已创建新的知识条目。".to_string(),
    }
}

fn character_id_for(entries: &[KnowledgeEntryData], name: &str) -> String {
    entries
        .iter()
        .find(|entry| entry.category == "character" && entry.name == name)
        .map(|entry| entry.id.clone())
        .unwrap_or_default()
}

fn character_state_from_delta(
    entries: &[KnowledgeEntryData],
    candidate: &StateDeltaCandidate,
    applied_item: &StateDeltaApplyItem,
) -> Option<CharacterStateSnapshot> {
    if candidate.category != "character" {
        return None;
    }

    let after = normalize_optional_text(&candidate.after);
    let summary = candidate.summary.trim();
    if after.is_none() && summary.is_empty() {
        return None;
    }
    let resolved_entry = applied_item
        .entry_id
        .as_ref()
        .and_then(|entry_id| entries.iter().find(|entry| &entry.id == entry_id));
    let character_name = resolved_entry
        .map(|entry| entry.name.clone())
        .unwrap_or_else(|| candidate.name.clone());
    let character_id = resolved_entry
        .map(|entry| entry.id.clone())
        .unwrap_or_else(|| character_id_for(entries, &character_name));

    let mut current_goals = Vec::new();
    if matches!(candidate.change_type.as_str(), "advanced" | "updated") {
        current_goals.push(summary.to_string());
    }

    let mut secrets_known = Vec::new();
    if candidate.change_type == "revealed"
        && candidate
            .known_by
            .iter()
            .any(|name| name == &character_name || name == &candidate.name)
    {
        secrets_known.push(
            after
                .clone()
                .unwrap_or_else(|| format!("{}：{}", summary, candidate.evidence)),
        );
    }
    if current_goals.is_empty()
        && secrets_known.is_empty()
        && (candidate.change_type != "moved" || after.is_none())
    {
        return None;
    }

    Some(CharacterStateSnapshot {
        character_id,
        character_name,
        chapter_ref: candidate.source_chapter.clone(),
        snapshot: CharacterStateDetail {
            emotional_state: String::new(),
            physical_state: String::new(),
            power_level: String::new(),
            key_possessions: Vec::new(),
            location: after
                .as_deref()
                .filter(|_| candidate.change_type == "moved")
                .unwrap_or_default()
                .to_string(),
            current_goals,
            secrets_known,
        },
        created_at: String::new(),
    })
}

fn chapter_titles(chapter_ref: &str) -> (String, String) {
    let mut parts = chapter_ref.splitn(2, " - ");
    let volume = parts.next().unwrap_or("").trim().to_string();
    let chapter = parts.next().unwrap_or(chapter_ref).trim().to_string();
    (volume, chapter)
}

fn build_confirmed_delta_summary(
    chapter_ref: &str,
    candidates: &[StateDeltaCandidate],
    applied: &[StateDeltaApplyItem],
) -> Option<TieredSummary> {
    if applied.is_empty() {
        return None;
    }

    let (volume, chapter_title) = chapter_titles(chapter_ref);
    let applied_indices = applied
        .iter()
        .map(|item| item.candidate_index)
        .collect::<HashSet<_>>();
    let mut lines = vec![format!("写后确认状态摘要：{}", chapter_ref)];
    for (idx, candidate) in candidates.iter().enumerate() {
        if !applied_indices.contains(&idx) {
            continue;
        }
        lines.push(format!(
            "- [{}] {} / {}：{}",
            candidate.category, candidate.name, candidate.change_type, candidate.summary
        ));
        if !candidate.evidence.trim().is_empty() {
            lines.push(format!(
                "  证据：{}",
                truncate_chars(&candidate.evidence, 120)
            ));
        }
    }

    let chapter_index = super::knowledge::chapter_order_from_ref(&chapter_title)
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(0);
    Some(TieredSummary {
        id: format!("state-delta-{}", stable_summary_id(chapter_ref)),
        volume,
        tier: 1,
        start_chapter: chapter_index,
        end_chapter: chapter_index,
        title: format!("{} 写后状态简报", chapter_title),
        content: lines.join("\n"),
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        sub_summary_ids: Vec::new(),
        updated_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        source_refs: Vec::new(),
        source_hash: String::new(),
        status: "unknown".to_string(),
        stale_reason: None,
        structured: None,
    })
}

fn stable_summary_id(input: &str) -> String {
    stable_summary_hash(input)
        .trim_start_matches("fnv64:")
        .to_owned()
}

fn confirmed_source(
    project_path: &str,
    chapter_ref: &str,
) -> Option<(usize, SummarySourceMaterial)> {
    let (volume, title) = chapter_titles(chapter_ref);
    let folder = sanitize_fs_name(&volume);
    let filename = format!("{}.md", sanitize_fs_name(&title));
    let outline = super::agent_context::load_outline_data(project_path);
    let chapters = super::agent_context::order_chapters_for_context(
        super::chapter::chapter_entries(project_path),
        outline.as_ref(),
    );
    let mut volume_chapters = chapters.iter().filter(|ch| ch.volume == folder).enumerate();
    let (index, chapter) = volume_chapters
        .clone()
        .find(|(_, ch)| ch.filename == filename)
        .or_else(|| volume_chapters.find(|(_, ch)| ch.title == title))?;
    let content = std::fs::read_to_string(
        Path::new(project_path)
            .join("chapters")
            .join(&folder)
            .join(&chapter.filename),
    )
    .ok()?;
    let position = outline
        .as_ref()
        .and_then(|book| super::agent_context::outline_context_order(book, chapter))
        .and_then(|(_, ordinal)| ordinal.checked_add(1))
        .unwrap_or(index + 1);
    Some((
        position,
        SummarySourceMaterial {
            title,
            reference: format!("{folder}/{}", chapter.filename),
            content,
        },
    ))
}

/// Only assign lines to verbatim evidence. Historical paraphrases retain a
/// chapter reference without a fabricated line number.
fn attach_evidence_locations(
    entries: &mut [KnowledgeEntryData],
    chapter_ref: &str,
    material: &SummarySourceMaterial,
) {
    let Some((volume, filename)) = material.reference.split_once('/') else {
        return;
    };
    let annotate = |record: &mut serde_json::Value| {
        if !delta_source_matches_chapter(record, chapter_ref) {
            return;
        }
        record["volume"] = serde_json::json!(volume);
        record["filename"] = serde_json::json!(filename);
        let Some(quote) = record["evidence"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let Some(offset) = material.content.find(quote) else {
            return;
        };
        let first = material.content[..offset]
            .bytes()
            .filter(|b| *b == b'\n')
            .count()
            + 1;
        let last = first + quote.bytes().filter(|b| *b == b'\n').count();
        record["line_start"] = serde_json::json!(first);
        record["line_end"] = serde_json::json!(last);
    };
    for entry in entries {
        entry.source_refs.iter_mut().for_each(annotate);
        for key in [
            "source_refs",
            "state_delta_history",
            "events",
            "status_history",
            "clues",
        ] {
            if let Some(items) = entry.attributes.get_mut(key).and_then(|v| v.as_array_mut()) {
                items.iter_mut().for_each(annotate);
            }
        }
    }
}

fn upsert_confirmed_delta_summary(
    project_path: &str,
    mut summary: TieredSummary,
    append: bool,
) -> Result<(), String> {
    let mut store = read_summary_store(project_path);
    if let Some(existing) = store
        .summaries
        .iter_mut()
        .find(|item| item.id == summary.id)
    {
        if append && existing.source_hash == summary.source_hash {
            let changes = summary
                .content
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or_default();
            summary.content = format!("{}\n{}", existing.content, changes);
            summary.created_at = existing.created_at.clone();
        }
        *existing = summary;
    } else {
        store.summaries.push(summary);
    }
    write_summary_store(project_path, &store)
}

// A character can move, change goals and learn a secret in one chapter. Each
// delta contributes only those fields it describes to the chapter snapshot.
fn save_delta_states(
    project_path: &str,
    chapter_ref: &str,
    replace: Option<&[CharacterStateSnapshot]>,
    changes: Vec<CharacterStateSnapshot>,
    now: &str,
) -> Result<usize, String> {
    let mut file = read_character_state_file(project_path)?;
    if let Some(legacy) = replace {
        undo_chapter_states(&mut file, chapter_ref, legacy);
    }
    let mut touched = HashSet::new();
    for mut change in changes {
        touched.insert(change.character_name.clone());
        change.created_at = now.to_owned();
        let same = |state: &CharacterStateSnapshot| {
            state.chapter_ref == chapter_ref && state.character_name == change.character_name
        };
        let current = file.states.iter_mut().find(|state| same(state));
        let origin = file
            .delta_origins
            .iter_mut()
            .find(|origin| same(&origin.applied));
        let before = current.as_deref().cloned();
        let after = if let Some(state) = current {
            state.created_at = change.created_at;
            state.character_id = change.character_id;
            let delta = change.snapshot;
            if !delta.location.is_empty() {
                state.snapshot.location = delta.location;
            }
            for goal in delta.current_goals {
                if !state.snapshot.current_goals.contains(&goal) {
                    state.snapshot.current_goals.push(goal);
                }
            }
            for secret in delta.secrets_known {
                if !state.snapshot.secrets_known.contains(&secret) {
                    state.snapshot.secrets_known.push(secret);
                }
            }
            state.clone()
        } else {
            file.states.push(change.clone());
            change
        };
        if let Some(origin) = origin {
            if before.as_ref() != Some(&origin.applied) {
                origin.before = before;
            }
            origin.applied = after;
        } else {
            file.delta_origins.push(DeltaStateOrigin {
                before,
                applied: after,
            });
        }
    }
    write_character_state_file(project_path, &file)?;
    Ok(touched.len())
}

fn apply_state_delta_candidates(
    entries: &mut Vec<KnowledgeEntryData>,
    candidates: Vec<StateDeltaCandidate>,
    selected_indices: &HashSet<usize>,
    chapter_ref: &str,
    now: &str,
) -> (StateDeltaApplyReport, Vec<CharacterStateSnapshot>) {
    let mut applied = Vec::new();
    let mut skipped = Vec::new();
    let mut character_states = Vec::new();
    let mut created_count = 0;
    let mut updated_count = 0;
    let mut warning_applied_count = 0;
    let mut blocked_count = 0;
    let candidate_count = candidates.len();

    for idx in selected_indices {
        if *idx >= candidate_count {
            skipped.push(StateDeltaApplyItem {
                candidate_index: *idx,
                category: String::new(),
                name: String::new(),
                action: "invalid_index".to_string(),
                entry_id: None,
                message: "候选索引不存在，未写入。".to_string(),
            });
        }
    }

    for (idx, candidate) in candidates.into_iter().enumerate() {
        if !selected_indices.contains(&idx) {
            skipped.push(StateDeltaApplyItem {
                candidate_index: idx,
                category: candidate.category,
                name: candidate.name,
                action: "skipped".to_string(),
                entry_id: None,
                message: "用户未选择该候选。".to_string(),
            });
            continue;
        }

        let mut candidate = normalize_candidate(candidate, chapter_ref);
        validate_candidate(&mut candidate, chapter_ref);
        let validation_index = build_validation_index(entries);
        apply_knowledge_validation(&mut candidate, &validation_index);

        if candidate.validation_status == DeltaValidationStatus::Blocked {
            blocked_count += 1;
            skipped.push(StateDeltaApplyItem {
                candidate_index: idx,
                category: candidate.category,
                name: candidate.name,
                action: "blocked".to_string(),
                entry_id: None,
                message: "候选变化仍存在阻断级问题，未写入长期记忆。".to_string(),
            });
            continue;
        }

        let mut item = apply_candidate_to_entries(entries, &candidate, now);
        item.candidate_index = idx;
        if item.action == "already_applied" {
            skipped.push(item);
            continue;
        }
        if candidate.validation_status == DeltaValidationStatus::Warning {
            warning_applied_count += 1;
        }

        if let Some(state) = character_state_from_delta(entries, &candidate, &item) {
            character_states.push(state);
        }
        if item.action == "created" {
            created_count += 1;
        } else if item.action == "updated" {
            updated_count += 1;
        }
        applied.push(item);
    }

    (
        StateDeltaApplyReport {
            version: 1,
            chapter_ref: chapter_ref.to_string(),
            content_hash: None,
            requested_count: selected_indices.len(),
            applied_count: applied.len(),
            skipped_count: skipped.len(),
            created_count,
            updated_count,
            warning_applied_count,
            blocked_count,
            character_state_count: 0,
            character_state_error: None,
            summary_count: 0,
            summary_error: None,
            applied,
            skipped,
        },
        character_states,
    )
}

/// 将用户确认过的状态 delta 写入知识库。阻断项会被后端再次拦截，避免前端绕过校验。
#[tauri::command]
pub async fn apply_state_delta(
    project_path: String,
    report_json: String,
    selected_indices: Vec<usize>,
) -> Result<GenericResult, String> {
    if selected_indices.is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未选择任何状态变化候选。".to_string()),
        });
    }

    let report: StateDeltaReport = serde_json::from_str(&report_json)
        .map_err(|err| format!("状态变化报告解析失败: {}", err))?;
    let content_hash = report.content_hash.clone();
    let _apply_lock = match acquire_state_delta_apply_lock(&project_path, &report.chapter_ref) {
        Ok(guard) => guard,
        Err(err) => {
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(err),
            });
        }
    };
    let mut selected_vec = selected_indices;
    selected_vec.sort_unstable();
    selected_vec.dedup();
    let selected = selected_vec.iter().copied().collect::<HashSet<_>>();
    let mut entries = read_all_knowledge_entries(&project_path);
    let source = confirmed_source(&project_path, &report.chapter_ref);
    if let Some(expected) = &content_hash {
        if !source
            .as_ref()
            .is_some_and(|(_, material)| &state_delta_content_hash(&material.content) == expected)
        {
            return Err(
                "章节尚未保存或正文已变更，请先保存正文，再重新预览并确认状态变化。".into(),
            );
        }
    }
    // Reconfirming a rewritten chapter supersedes its previous deltas. Work
    // in memory until validation succeeds so an invalid selection is harmless.
    let previous = synced_chapters(&project_path)
        .into_iter()
        .find(|r| r.chapter_ref == report.chapter_ref);
    let rewritten = previous.as_ref().is_some_and(|r| {
        content_hash
            .as_ref()
            .is_some_and(|hash| hash != &r.content_hash)
    });
    let legacy = rewritten.then(|| legacy_delta_snapshots(&entries, &report.chapter_ref));
    if rewritten {
        rollback_knowledge_entries_for_chapter(&mut entries, &report.chapter_ref);
    }
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let source_candidates = report.candidates.clone();
    let (mut apply_report, character_states) = apply_state_delta_candidates(
        &mut entries,
        report.candidates,
        &selected,
        &report.chapter_ref,
        &now,
    );
    apply_report.content_hash = content_hash.clone();

    if apply_report.applied_count == 0 {
        let already_applied = apply_report
            .skipped
            .iter()
            .filter(|item| item.action == "already_applied")
            .count()
            == selected.len();
        return Ok(GenericResult {
            success: already_applied,
            data: Some(serde_json::to_string_pretty(&apply_report).unwrap_or_default()),
            error: (!already_applied).then(|| "没有可写入的状态变化候选。".to_string()),
        });
    }

    if let Some((_, material)) = &source {
        attach_evidence_locations(&mut entries, &report.chapter_ref, material);
    }
    write_knowledge_entries(&project_path, &entries)?;
    if rewritten || !character_states.is_empty() {
        match save_delta_states(
            &project_path,
            &report.chapter_ref,
            legacy.as_deref(),
            character_states,
            &now,
        ) {
            Ok(count) => apply_report.character_state_count = count,
            Err(err) if rewritten => return Err(err),
            Err(err) => {
                apply_report.character_state_error = Some(err);
            }
        }
    }
    if let Some(mut summary) = build_confirmed_delta_summary(
        &apply_report.chapter_ref,
        &source_candidates,
        &apply_report.applied,
    ) {
        if let Some((index, material)) = source {
            summary.start_chapter = index;
            summary.end_chapter = index;
            summary.source_refs.push(material.reference.clone());
            summary.source_hash = source_hash_from_materials(&[material]);
            summary.status = "fresh".to_owned();
        }
        match upsert_confirmed_delta_summary(
            &project_path,
            summary,
            previous.is_some() && !rewritten,
        ) {
            Ok(()) => {
                apply_report.summary_count = 1;
            }
            Err(err) => {
                apply_report.summary_error = Some(err);
            }
        }
    }
    if let Some(content_hash) = content_hash {
        let prior_count = previous
            .filter(|_| !rewritten)
            .map_or(0, |record| record.applied_count);
        upsert_state_delta_sync_record(
            &project_path,
            StateDeltaSyncRecord {
                version: 1,
                chapter_ref: apply_report.chapter_ref.clone(),
                content_hash,
                applied_at: now.clone(),
                applied_count: prior_count + apply_report.applied_count,
                selected_indices: selected_vec,
            },
        )?;
    }

    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&apply_report).unwrap_or_default()),
        error: None,
    })
}

/// 预览章节写后状态变化候选，不写入知识库。后续确认流程会基于该报告生成可审计 delta。
#[tauri::command]
pub async fn preview_state_delta(
    app: tauri::AppHandle,
    project_path: String,
    content: String,
    volume_title: String,
    chapter_title: String,
    endpoint: String,
    api_key: String,
    model: String,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    llm_debug_enabled: Option<bool>,
    max_tokens: Option<u32>,
) -> Result<GenericResult, String> {
    if content.trim().is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("章节内容为空，无法生成状态变化候选。".to_string()),
        });
    }

    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let api_url = normalize_chat_url(&endpoint);
    let chapter_ref = format!("{} - {}", volume_title, chapter_title);
    let content_hash = state_delta_content_hash(&content);
    let scope = writing_scope(
        &project_path,
        &ChapterContextRequest {
            volume_title: Some(volume_title),
            chapter_title: Some(chapter_title.clone()),
            chapter_filename: Some(format!("{}.md", sanitize_fs_name(&chapter_title))),
            ..Default::default()
        },
    );
    let memory = StoryMemory::load(&project_path, &scope);
    let validation_index = build_validation_index(&memory.entries);
    let existing_state = build_existing_state_context(&memory.entries, &memory.states);
    let debug = LlmDebugConfig::new(llm_debug_enabled, "preview_state_delta");
    let content_excerpt = truncate_chars(&content, 50000);

    let prompt = format!(
        r#"你是长篇小说状态机审校员。请只根据“本章正文”和“已有状态摘要”生成候选状态变化 delta，不要直接确认事实，不要补设定。

输出必须是合法 JSON 对象，格式：
{{
  "candidates": [
    {{
      "category": "character|relationship|location|item|plot_thread|timeline|faction",
      "name": "实体或事件名",
      "change_type": "created|updated|moved|revealed|hinted|planted|advanced|partially_resolved|resolved|abandoned|invalidated|regressed",
      "summary": "候选变化摘要",
      "before": "如正文或已有状态能证明，填写变化前状态；否则省略",
      "after": "如正文能证明，填写变化后状态；否则省略",
      "source_chapter": "{chapter_ref}",
      "known_by": ["正文明确写出已得知此事实的角色名，未明确则空数组"],
      "evidence": "可定位的本章原文短摘录，逐字引用",
      "confidence": 0.0
    }}
  ],
  "warnings": ["无法确定或可能冲突的事项"]
}}

要求：
- 每条候选必须有 source_chapter 和 evidence。
- known_by 只填明确的知情角色。向作者或读者揭示角色的秘密，不能推断其他角色知情。伏笔已回收用 resolved，原线索失效用 invalidated。
- 如果不确定，降低 confidence 或放入 warnings，不要编造。
- 只输出 JSON，不要 Markdown，不要解释。

已有状态摘要：
{existing_state}

本章正文：
{content_excerpt}"#
    );

    let body = build_chat_completion_body(
        model,
        serde_json::json!([
            {"role": "system", "content": "你只输出合法 JSON 对象；禁止 Markdown、代码围栏、解释性文字。"},
            {"role": "user", "content": prompt}
        ]),
        0.2,
        max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS).min(16000),
        false,
        Some(serde_json::json!({ "type": "json_object" })),
    );

    let client = match build_http_client(Some(std::time::Duration::from_secs(180)), &proxy_config) {
        Ok(client) => client,
        Err(err) => {
            emit_llm_error(&app, &err);
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(err),
            });
        }
    };

    let started_at = std::time::Instant::now();
    emit_llm_debug_log(
        &app,
        &debug,
        "request",
        "POST",
        &api_url,
        Some(&body),
        None,
        None,
        None,
    );
    let _ = app.emit("state-delta-progress", "正在生成候选状态变化...");

    let response = match client
        .post(&api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(err) => {
            let message = format!("状态变化候选生成失败: {}", err);
            emit_llm_error(&app, &message);
            emit_llm_debug_log(
                &app,
                &debug,
                "error",
                "POST",
                &api_url,
                Some(&body),
                None,
                Some(started_at.elapsed().as_millis()),
                Some(serde_json::json!({ "error": message })),
            );
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(message),
            });
        }
    };

    let status = response.status();
    if !status.is_success() {
        let body_text = response.text().await.unwrap_or_default();
        emit_llm_error(&app, &body_text);
        emit_llm_debug_log(
            &app,
            &debug,
            "error",
            "POST",
            &api_url,
            Some(&body),
            Some(status.as_u16()),
            Some(started_at.elapsed().as_millis()),
            Some(serde_json::json!({ "response_body": body_text })),
        );
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("API 错误 {}: {}", status, body_text)),
        });
    }

    emit_llm_debug_log(
        &app,
        &debug,
        "response",
        "POST",
        &api_url,
        Some(&body),
        Some(status.as_u16()),
        Some(started_at.elapsed().as_millis()),
        None,
    );

    let json = response
        .json::<serde_json::Value>()
        .await
        .map_err(|err| format!("JSON 解析失败: {}", err))?;
    let raw_text = json
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .unwrap_or("{}");

    let mut report = parse_state_delta_report(raw_text, &chapter_ref, Some(&validation_index));
    report.content_hash = Some(content_hash);
    emit_llm_debug_log(
        &app,
        &debug,
        "state_delta_report",
        "LOCAL",
        "preview_state_delta",
        None,
        None,
        Some(started_at.elapsed().as_millis()),
        Some(serde_json::to_value(&report).unwrap_or_else(|_| serde_json::json!({}))),
    );

    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())),
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::character_state::{read_all_character_states, write_all_character_states};
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;

    fn knowledge_entry(
        category: &str,
        name: &str,
        attributes: serde_json::Value,
    ) -> KnowledgeEntryData {
        let attributes = attributes
            .as_object()
            .map(|object| {
                object
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect::<HashMap<_, _>>()
            })
            .unwrap_or_default();

        KnowledgeEntryData {
            id: format!("{}-{}", category, name),
            category: category.to_string(),
            name: name.to_string(),
            description: format!("{} 的既有知识条目", name),
            attributes,
            source_refs: Vec::new(),
            confidence: 1.0,
            status: "confirmed".to_string(),
            first_appearance: String::new(),
            last_updated: String::new(),
            related_entries: Vec::new(),
        }
    }

    fn has_issue(candidate: &StateDeltaCandidate, code: &str) -> bool {
        candidate
            .validation_issues
            .iter()
            .any(|issue| issue.code == code)
    }

    fn temp_project_path(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("novel-ai-writer-{}-{}", label, unique))
    }

    #[test]
    fn state_delta_sync_status_detects_stale_content() {
        let project_path = temp_project_path("state-delta-sync");
        let project = project_path.to_string_lossy().to_string();
        let chapter_ref = "第一卷 - 第一章";
        let original = "林照抵达城北水闸。";

        upsert_state_delta_sync_record(
            &project,
            StateDeltaSyncRecord {
                version: 1,
                chapter_ref: chapter_ref.to_string(),
                content_hash: state_delta_content_hash(original),
                applied_at: "2026-07-02 12:00:00".to_string(),
                applied_count: 2,
                selected_indices: vec![0, 1],
            },
        )
        .expect("sync record should be written");

        let synced = build_state_delta_sync_status(&project, chapter_ref, original);
        assert_eq!(synced.status, "synced");
        assert_eq!(synced.applied_count, 2);

        let stale = build_state_delta_sync_status(&project, chapter_ref, "林照退回旧街。");
        assert_eq!(stale.status, "stale");
        assert_ne!(stale.current_hash, stale.recorded_hash.unwrap());

        let _ = fs::remove_dir_all(project_path);
    }

    #[test]
    fn rollback_state_delta_removes_chapter_delta_artifacts() {
        let project_path = temp_project_path("state-delta-rollback");
        let project = project_path.to_string_lossy().to_string();
        let chapter_ref = "第一卷 - 第二章";
        let previous_ref = "第一卷 - 第一章";

        let mut entries = vec![
            knowledge_entry(
                "item",
                "青铜符",
                serde_json::json!({
                    "created_by": "state_delta_confirmation",
                    "source_refs": [{ "chapter": chapter_ref, "summary": "青铜符出现" }],
                    "state_delta_history": [{ "chapter": chapter_ref, "summary": "青铜符出现", "change_type": "created", "confidence": 0.9 }]
                }),
            ),
            knowledge_entry(
                "plot_thread",
                "水闸疑云",
                serde_json::json!({
                    "status": "active",
                    "last_delta_summary": "守闸人失踪",
                    "last_delta_chapter": chapter_ref,
                    "last_after": "疑云扩大",
                    "source_refs": [
                        { "chapter": previous_ref, "summary": "听见异响" },
                        { "chapter": chapter_ref, "summary": "守闸人失踪" }
                    ],
                    "state_delta_history": [
                        { "chapter": previous_ref, "summary": "听见异响", "change_type": "planted", "confidence": 0.8, "after": "疑点出现" },
                        { "chapter": chapter_ref, "summary": "守闸人失踪", "change_type": "advanced", "confidence": 0.9, "after": "疑云扩大" }
                    ],
                    "status_history": [
                        { "chapter": previous_ref, "status": "planted" },
                        { "chapter": chapter_ref, "status": "active", "created_by":"state_delta_confirmation" }
                    ],
                    "clues": [
                        { "chapter": previous_ref, "content": "水声异常" },
                        { "chapter": chapter_ref, "content": "守闸人失踪" }
                    ]
                }),
            ),
        ];
        entries[0].first_appearance = chapter_ref.to_string();

        let (removed_entries, updated_entries) =
            rollback_knowledge_entries_for_chapter(&mut entries, chapter_ref);
        assert_eq!(removed_entries, 1);
        assert_eq!(updated_entries, 1);
        assert!(entries.iter().all(|entry| entry.name != "青铜符"));
        let thread = entries
            .iter()
            .find(|entry| entry.name == "水闸疑云")
            .expect("existing plot thread should remain");
        assert_eq!(
            thread
                .attributes
                .get("last_delta_chapter")
                .and_then(|value| value.as_str()),
            Some(previous_ref)
        );
        assert_eq!(
            thread
                .attributes
                .get("status")
                .and_then(|value| value.as_str()),
            Some("planted")
        );
        assert_eq!(
            thread
                .attributes
                .get("state_delta_history")
                .and_then(|value| value.as_array())
                .map(Vec::len),
            Some(1)
        );

        write_all_character_states(
            &project,
            &[
                CharacterStateSnapshot {
                    character_id: "char-linzhao".to_string(),
                    character_name: "林照".to_string(),
                    chapter_ref: chapter_ref.to_string(),
                    snapshot: CharacterStateDetail {
                        emotional_state: "警惕".to_string(),
                        physical_state: String::new(),
                        power_level: String::new(),
                        key_possessions: Vec::new(),
                        location: "水闸".to_string(),
                        current_goals: vec!["追查守闸人".to_string()],
                        secrets_known: Vec::new(),
                    },
                    created_at: "2026-07-02 12:00:00".to_string(),
                },
                CharacterStateSnapshot {
                    character_id: "char-linzhao".to_string(),
                    character_name: "林照".to_string(),
                    chapter_ref: previous_ref.to_string(),
                    snapshot: CharacterStateDetail {
                        emotional_state: "疑惑".to_string(),
                        physical_state: String::new(),
                        power_level: String::new(),
                        key_possessions: Vec::new(),
                        location: "旧街".to_string(),
                        current_goals: Vec::new(),
                        secrets_known: Vec::new(),
                    },
                    created_at: "2026-07-02 11:00:00".to_string(),
                },
            ],
        )
        .expect("character states should be written");
        // Mark the target snapshot as generated. The previous one was manually authored.
        let mut file = read_character_state_file(&project).unwrap();
        file.delta_origins.push(DeltaStateOrigin {
            before: None,
            applied: file.states[0].clone(),
        });
        write_character_state_file(&project, &file).unwrap();
        assert_eq!(
            rollback_character_states_for_chapter(&project, chapter_ref, &[])
                .expect("character rollback should succeed"),
            1
        );
        assert_eq!(read_all_character_states(&project).len(), 1);

        write_summary_store(
            &project,
            &super::super::summaries::TieredSummaryStore {
                summaries: vec![
                    TieredSummary {
                        id: format!("state-delta-{}", stable_summary_id(chapter_ref)),
                        volume: "第一卷".to_string(),
                        tier: 1,
                        start_chapter: 2,
                        end_chapter: 2,
                        title: "第二章写后状态简报".to_string(),
                        content: "守闸人失踪".to_string(),
                        created_at: "2026-07-02 12:00:00".to_string(),
                        sub_summary_ids: Vec::new(),
                        updated_at: "2026-07-02 12:00:00".to_string(),
                        source_refs: Vec::new(),
                        source_hash: String::new(),
                        status: "unknown".to_string(),
                        stale_reason: None,
                        structured: None,
                    },
                    TieredSummary {
                        id: "other-summary".to_string(),
                        volume: "第一卷".to_string(),
                        tier: 1,
                        start_chapter: 1,
                        end_chapter: 1,
                        title: "第一章摘要".to_string(),
                        content: "水声异常".to_string(),
                        created_at: "2026-07-02 11:00:00".to_string(),
                        sub_summary_ids: Vec::new(),
                        updated_at: "2026-07-02 11:00:00".to_string(),
                        source_refs: Vec::new(),
                        source_hash: String::new(),
                        status: "unknown".to_string(),
                        stale_reason: None,
                        structured: None,
                    },
                ],
            },
        )
        .expect("summary store should be written");
        assert_eq!(
            rollback_summaries_for_chapter(&project, chapter_ref)
                .expect("summary rollback should succeed"),
            1
        );
        assert_eq!(read_summary_store(&project).summaries.len(), 1);

        upsert_state_delta_sync_record(
            &project,
            StateDeltaSyncRecord {
                version: 1,
                chapter_ref: chapter_ref.to_string(),
                content_hash: state_delta_content_hash("本章正文"),
                applied_at: "2026-07-02 12:00:00".to_string(),
                applied_count: 1,
                selected_indices: vec![0],
            },
        )
        .expect("sync record should be written");
        assert_eq!(
            remove_state_delta_sync_record(&project, chapter_ref)
                .expect("sync rollback should succeed"),
            1
        );
        assert_eq!(
            build_state_delta_sync_status(&project, chapter_ref, "本章正文").status,
            "none"
        );

        let _ = fs::remove_dir_all(project_path);
    }

    #[test]
    fn legacy_snapshot_rollback_requires_exact_automatic_content() {
        let chapter = "卷一 - 第一章";
        let entry = knowledge_entry(
            "character",
            "甲",
            serde_json::json!({"state_delta_history":[{
                "chapter":chapter,"recorded_at":"2026-06-12","summary":"甲到了旧街","evidence":"甲到了旧街",
                "change_type":"moved","after":"旧街"
            }]}),
        );
        let legacy = legacy_delta_snapshots(&[entry], chapter);
        let mut file = CharacterStatesFile::default();
        file.states.push(legacy[0].clone());
        file.states[0].snapshot.power_level = "筑基".into();
        assert_eq!(undo_chapter_states(&mut file, chapter, &legacy), 0);
        file.states[0].snapshot.power_level.clear();
        assert_eq!(undo_chapter_states(&mut file, chapter, &legacy), 1);
        assert!(file.states.is_empty());
    }

    #[tokio::test]
    async fn rewriting_and_rolling_back_only_undo_confirmed_changes() {
        use serde_json::json;
        let root = temp_project_path("delta-manual");
        let path = root.to_str().unwrap();
        let chapter = "卷一 - 第一章";
        let file = root.join("chapters/卷一/第一章.md");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let manual = |name: &str| -> CharacterStateSnapshot {
            serde_json::from_value(
                json!({"chapter_ref":chapter,"character_name":name,"character_id":name,
                "snapshot":{"power_level":"筑基","location":"城门","key_possessions":["短剑"]}}),
            )
            .unwrap()
        };
        let original = vec![manual("甲"), manual("乙")];
        write_all_character_states(path, &original).unwrap();
        let timeline = knowledge_entry(
            "timeline",
            main_timeline_name(),
            json!({
                "events":[{"chapter_ref":chapter,"name":"作者设定"}],
                "source_refs":[{"chapter":chapter,"evidence":"作者设定"}],
            }),
        );
        write_knowledge_entries(path, &[timeline]).unwrap();
        let confirm = |text: &str, candidates: serde_json::Value| {
            fs::write(&file, text).unwrap();
            let mut report = parse_state_delta_report(
                &json!({"candidates":candidates}).to_string(),
                chapter,
                None,
            );
            report.content_hash = Some(state_delta_content_hash(text));
            let selected = (0..report.candidates.len()).collect();
            apply_state_delta(
                path.into(),
                serde_json::to_string(&report).unwrap(),
                selected,
            )
        };
        let moved = |who: &str| {
            json!({"category":"character","name":who,"change_type":"moved",
                "summary":"抵达东门","after":"东门","evidence":"抵达东门","confidence":1.0})
        };
        assert!(confirm("甲丙抵达东门。",json!([moved("甲"),moved("丙"),
            {"category":"timeline","name":"旧事件","change_type":"created","summary":"抵达东门","evidence":"抵达东门","confidence":1.0}
        ])).await.unwrap().success);
        let states = read_all_character_states(path);
        assert_eq!(states.len(), 3);
        assert_eq!(states[0].snapshot.location, "东门");
        assert!(confirm("铜符碎裂了。",json!([
            {"category":"item","name":"铜符","change_type":"created","summary":"铜符碎裂","evidence":"铜符碎裂","confidence":1.0}
        ])).await.unwrap().success);
        assert_eq!(read_all_character_states(path), original);
        let entries = read_all_knowledge_entries(path);
        let timeline = entries
            .iter()
            .find(|entry| entry.category == "timeline")
            .unwrap();
        assert_eq!(timeline.source_refs.len(), 1);
        assert_eq!(timeline.source_refs[0]["evidence"], "作者设定");
        assert_eq!(timeline.attributes["events"].as_array().unwrap().len(), 1);
        assert_eq!(timeline.attributes["events"][0]["name"], "作者设定");
        assert!(
            confirm("甲丙抵达东门。", json!([moved("甲"), moved("丙")]))
                .await
                .unwrap()
                .success
        );
        let mut edited = read_all_character_states(path);
        edited[0].snapshot.location = "作者修正".into();
        write_all_character_states(path, &edited).unwrap();
        rollback_state_delta_for_chapter(path.into(), "卷一".into(), "第一章".into())
            .await
            .unwrap();
        assert_eq!(read_all_character_states(path), &edited[..2]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn state_delta_apply_lock_blocks_duplicate_until_guard_drops() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock should be after unix epoch")
            .as_nanos();
        let project_path = format!("C:/tmp/state-delta-lock-{}", unique);
        let chapter_ref = "第一卷 - 第一章";

        let first = acquire_state_delta_apply_lock(&project_path, chapter_ref)
            .expect("first state delta lock should be acquired");
        let duplicate = acquire_state_delta_apply_lock(&project_path, chapter_ref);
        assert!(duplicate.is_err());

        drop(first);
        let after_drop = acquire_state_delta_apply_lock(&project_path, chapter_ref);
        assert!(after_drop.is_ok());
    }

    #[test]
    fn parses_and_normalizes_state_delta_candidates() {
        let raw = r#"{
          "candidates": [
            {
              "category": "character",
              "name": "林照",
              "change_type": "moved",
              "summary": "林照抵达城北水闸",
              "after": "城北水闸",
              "evidence": "林照站在城北水闸下",
              "confidence": 0.8
            },
            {
              "category": "timeline",
              "name": "",
              "change_type": "updated",
              "summary": "缺少名称",
              "evidence": "无效"
            }
          ],
          "warnings": ["水闸换防时间不确定"]
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", None);
        assert_eq!(report.version, 1);
        assert_eq!(report.candidates.len(), 2);
        assert_eq!(report.candidates[0].source_chapter, "第一卷 - 第一章");
        assert_eq!(report.valid_count, 1);
        assert_eq!(report.blocked_count, 1);
        assert_eq!(report.warnings.len(), 1);
        assert_eq!(
            report.candidates[1].validation_status,
            DeltaValidationStatus::Blocked
        );
    }

    #[test]
    fn marks_duplicate_and_unknown_delta_candidates() {
        let raw = r#"{
          "candidates": [
            {
              "category": "magic",
              "name": "铜符",
              "change_type": "invented",
              "summary": "铜符突然升级",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "铜符发亮",
              "confidence": 0.2
            },
            {
              "category": "item",
              "name": "铜符",
              "change_type": "updated",
              "summary": "铜符发亮",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "铜符发亮",
              "confidence": 0.8
            },
            {
              "category": "item",
              "name": "铜符",
              "change_type": "updated",
              "summary": "铜符发亮",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "铜符发亮",
              "confidence": 0.8
            }
          ],
          "warnings": []
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", None);
        assert_eq!(report.candidates.len(), 3);
        assert_eq!(report.blocked_count, 1);
        assert_eq!(report.warning_count, 2);
        assert!(report.candidates[0]
            .validation_issues
            .iter()
            .any(|issue| issue.code == "unknown_category"));
        assert!(report.candidates[1]
            .validation_issues
            .iter()
            .any(|issue| issue.code == "duplicate_candidate"));
    }

    #[test]
    fn warns_when_candidate_matches_existing_alias() {
        let entries = vec![knowledge_entry(
            "character",
            "林照",
            serde_json::json!({ "aliases": ["小林"] }),
        )];
        let validation_index = build_validation_index(&entries);
        let raw = r#"{
          "candidates": [
            {
              "category": "character",
              "name": "小林",
              "change_type": "updated",
              "summary": "小林决定守住水闸",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "小林按住闸柄，没有退后",
              "confidence": 0.7
            }
          ],
          "warnings": []
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", Some(&validation_index));

        assert_eq!(report.warning_count, 1);
        assert_eq!(
            report.candidates[0].validation_status,
            DeltaValidationStatus::Warning
        );
        assert!(has_issue(&report.candidates[0], "alias_match"));
    }

    #[test]
    fn warns_when_name_conflicts_with_existing_entries() {
        let entries = vec![
            knowledge_entry("item", "青铜符", serde_json::json!({})),
            knowledge_entry("location", "青铜符", serde_json::json!({})),
        ];
        let validation_index = build_validation_index(&entries);
        let raw = r#"{
          "candidates": [
            {
              "category": "plot_thread",
              "name": "青铜符",
              "change_type": "planted",
              "summary": "青铜符成为新的疑点",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "青铜符的纹路忽然亮起",
              "confidence": 0.8
            }
          ],
          "warnings": []
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", Some(&validation_index));

        assert_eq!(report.warning_count, 1);
        assert!(has_issue(
            &report.candidates[0],
            "same_name_different_category"
        ));
        assert!(has_issue(&report.candidates[0], "same_name_multi_category"));
        assert!(has_issue(
            &report.candidates[0],
            "same_name_multiple_entries"
        ));
    }

    #[test]
    fn warns_when_timeline_candidate_lacks_order_hint() {
        let entries = vec![knowledge_entry(
            "timeline",
            "水闸夜巡",
            serde_json::json!({ "events": [{ "summary": "林照抵达水闸" }] }),
        )];
        let validation_index = build_validation_index(&entries);
        let raw = r#"{
          "candidates": [
            {
              "category": "timeline",
              "name": "水闸异响",
              "change_type": "created",
              "summary": "水闸深处传来异响",
              "before": "",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "水闸深处传来一下沉闷的响声",
              "confidence": 0.8
            }
          ],
          "warnings": []
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", Some(&validation_index));

        assert_eq!(report.warning_count, 1);
        assert!(has_issue(
            &report.candidates[0],
            "timeline_order_needs_review"
        ));
    }

    #[test]
    fn warns_when_plot_thread_transition_needs_review() {
        let entries = vec![knowledge_entry(
            "plot_thread",
            "水闸疑云",
            serde_json::json!({ "status": "resolved" }),
        )];
        let validation_index = build_validation_index(&entries);
        let raw = r#"{
          "candidates": [
            {
              "category": "plot_thread",
              "name": "水闸疑云",
              "change_type": "advanced",
              "summary": "水闸疑云继续推进",
              "source_chapter": "第一卷 - 第一章",
              "evidence": "水闸疑云并没有真正结束",
              "confidence": 0.8
            }
          ],
          "warnings": []
        }"#;

        let report = parse_state_delta_report(raw, "第一卷 - 第一章", Some(&validation_index));

        assert_eq!(report.warning_count, 1);
        assert!(has_issue(
            &report.candidates[0],
            "plot_thread_transition_review"
        ));
    }

    #[test]
    fn applies_selected_state_delta_to_knowledge_entries() {
        let mut entries = vec![knowledge_entry(
            "plot_thread",
            "水闸疑云",
            serde_json::json!({ "status": "planted" }),
        )];
        let candidates = vec![
            StateDeltaCandidate {
                category: "plot_thread".to_string(),
                name: "水闸疑云".to_string(),
                change_type: "advanced".to_string(),
                summary: "水闸疑云推进到守闸人失踪。".to_string(),
                before: Some("只有水声异常".to_string()),
                after: Some("守闸人失踪".to_string()),
                source_chapter: "第一卷 - 第一章".to_string(),
                known_by: vec![],
                evidence: "守闸人没有按时出现".to_string(),
                confidence: 0.9,
                validation_status: DeltaValidationStatus::Valid,
                validation_issues: Vec::new(),
            },
            StateDeltaCandidate {
                category: "item".to_string(),
                name: "青铜符".to_string(),
                change_type: "created".to_string(),
                summary: "青铜符第一次出现。".to_string(),
                before: None,
                after: Some("林照取得青铜符".to_string()),
                source_chapter: "第一卷 - 第一章".to_string(),
                known_by: vec![],
                evidence: "青铜符落进林照掌心".to_string(),
                confidence: 0.8,
                validation_status: DeltaValidationStatus::Valid,
                validation_issues: Vec::new(),
            },
        ];
        let selected = HashSet::from([0_usize, 1_usize]);

        let (report, character_states) = apply_state_delta_candidates(
            &mut entries,
            candidates,
            &selected,
            "第一卷 - 第一章",
            "2026-07-02 12:00:00",
        );

        assert_eq!(report.applied_count, 2);
        assert!(character_states.is_empty());
        assert_eq!(report.created_count, 1);
        assert_eq!(report.updated_count, 1);
        let thread = entries
            .iter()
            .find(|entry| entry.category == "plot_thread" && entry.name == "水闸疑云")
            .unwrap();
        assert_eq!(
            thread
                .attributes
                .get("status")
                .and_then(|value| value.as_str()),
            Some("active")
        );
        assert!(thread
            .attributes
            .get("state_delta_history")
            .and_then(|value| value.as_array())
            .is_some_and(|items| items.len() == 1));
        let item = entries
            .iter()
            .find(|entry| entry.category == "item" && entry.name == "青铜符")
            .unwrap();
        assert_eq!(
            item.attributes
                .get("fact_status")
                .and_then(|value| value.as_str()),
            Some("confirmed")
        );
    }

    #[test]
    fn apply_state_delta_skips_blocked_candidates() {
        let mut entries = Vec::new();
        let candidates = vec![StateDeltaCandidate {
            category: "magic".to_string(),
            name: "不存在的类别".to_string(),
            change_type: "created".to_string(),
            summary: "不应写入。".to_string(),
            before: None,
            after: None,
            source_chapter: "第一卷 - 第一章".to_string(),
            known_by: vec![],
            evidence: "证据足够长".to_string(),
            confidence: 0.8,
            validation_status: DeltaValidationStatus::Valid,
            validation_issues: Vec::new(),
        }];
        let selected = HashSet::from([0_usize]);

        let (report, character_states) = apply_state_delta_candidates(
            &mut entries,
            candidates,
            &selected,
            "第一卷 - 第一章",
            "2026-07-02 12:00:00",
        );

        assert_eq!(report.applied_count, 0);
        assert_eq!(report.blocked_count, 1);
        assert!(character_states.is_empty());
        assert!(entries.is_empty());
    }

    #[test]
    fn apply_state_delta_merges_alias_candidates() {
        let mut entries = vec![knowledge_entry(
            "character",
            "林照",
            serde_json::json!({ "aliases": ["小林"] }),
        )];
        let candidates = vec![StateDeltaCandidate {
            category: "character".to_string(),
            name: "小林".to_string(),
            change_type: "updated".to_string(),
            summary: "小林决定留下守闸。".to_string(),
            before: None,
            after: Some("留下守闸".to_string()),
            source_chapter: "第一卷 - 第一章".to_string(),
            known_by: vec![],
            evidence: "小林说他会守到天亮".to_string(),
            confidence: 0.8,
            validation_status: DeltaValidationStatus::Valid,
            validation_issues: Vec::new(),
        }];
        let selected = HashSet::from([0_usize]);

        let (report, character_states) = apply_state_delta_candidates(
            &mut entries,
            candidates,
            &selected,
            "第一卷 - 第一章",
            "2026-07-02 12:00:00",
        );

        assert_eq!(report.applied_count, 1);
        assert_eq!(report.updated_count, 1);
        assert_eq!(report.character_state_count, 0);
        assert_eq!(character_states.len(), 1);
        assert_eq!(character_states[0].character_name, "林照");
        assert_eq!(
            character_states[0].snapshot.current_goals[0],
            "小林决定留下守闸。"
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "林照");
        assert_eq!(report.applied[0].message, "已按别名合并到「林照」。");
    }

    #[test]
    fn apply_state_delta_appends_timeline_events_to_main_timeline() {
        let mut entries = vec![knowledge_entry(
            "timeline",
            "主线时间轴",
            serde_json::json!({ "events": [{ "summary": "旧事件" }] }),
        )];
        let candidates = vec![StateDeltaCandidate {
            category: "timeline".to_string(),
            name: "水闸异响".to_string(),
            change_type: "created".to_string(),
            summary: "水闸深处传来异响。".to_string(),
            before: Some("林照抵达水闸后".to_string()),
            after: None,
            source_chapter: "第一卷 - 第一章".to_string(),
            known_by: vec![],
            evidence: "水闸深处传来沉闷的响声".to_string(),
            confidence: 0.9,
            validation_status: DeltaValidationStatus::Valid,
            validation_issues: Vec::new(),
        }];
        let selected = HashSet::from([0_usize, 9_usize]);

        let (report, character_states) = apply_state_delta_candidates(
            &mut entries,
            candidates,
            &selected,
            "第一卷 - 第一章",
            "2026-07-02 12:00:00",
        );

        assert_eq!(report.applied_count, 1);
        assert!(character_states.is_empty());
        assert_eq!(report.skipped_count, 1);
        assert_eq!(report.skipped[0].action, "invalid_index");
        assert_eq!(entries.len(), 1);
        let events = entries[0]
            .attributes
            .get("events")
            .and_then(|value| value.as_array())
            .unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1].get("name").and_then(|value| value.as_str()),
            Some("水闸异响")
        );
    }

    #[test]
    fn builds_confirmed_delta_summary_from_applied_items() {
        let candidates = vec![StateDeltaCandidate {
            category: "character".to_string(),
            name: "林照".to_string(),
            change_type: "moved".to_string(),
            summary: "林照抵达城北水闸。".to_string(),
            before: None,
            after: Some("城北水闸".to_string()),
            source_chapter: "第一卷 - 第一章".to_string(),
            known_by: vec![],
            evidence: "林照站在城北水闸下".to_string(),
            confidence: 0.9,
            validation_status: DeltaValidationStatus::Valid,
            validation_issues: Vec::new(),
        }];
        let applied = vec![StateDeltaApplyItem {
            candidate_index: 0,
            category: "character".to_string(),
            name: "林照".to_string(),
            action: "created".to_string(),
            entry_id: Some("char-linzhao".to_string()),
            message: "已创建新的知识条目。".to_string(),
        }];

        let summary =
            build_confirmed_delta_summary("第一卷 - 第一章", &candidates, &applied).unwrap();

        assert_eq!(summary.volume, "第一卷");
        assert_eq!(summary.tier, 1);
        assert!(summary.content.contains("林照抵达城北水闸"));
        assert!(summary.content.contains("林照站在城北水闸下"));
    }
}
