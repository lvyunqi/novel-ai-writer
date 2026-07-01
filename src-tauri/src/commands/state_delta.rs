use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::character_state::read_all_character_states;
use super::common::GenericResult;
use super::knowledge::{read_all_knowledge_entries, KnowledgeEntryData};
use super::llm_shared::{
    build_chat_completion_body, build_http_client, emit_llm_debug_log, emit_llm_error,
    normalize_chat_url, LlmDebugConfig, LlmProxyConfig, DEFAULT_LLM_MAX_TOKENS,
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
    pub candidates: Vec<StateDeltaCandidate>,
    pub warnings: Vec<String>,
    pub blocked_count: usize,
    pub warning_count: usize,
    pub valid_count: usize,
    pub raw_model_text: String,
}

fn default_validation_status() -> DeltaValidationStatus {
    DeltaValidationStatus::Valid
}

fn truncate_chars(input: &str, limit: usize) -> String {
    input.chars().take(limit).collect()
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
        "planted",
        "advanced",
        "resolved",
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

fn build_existing_state_context(project_path: &str, entries: &[KnowledgeEntryData]) -> String {
    let states = read_all_character_states(project_path);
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
            DeltaIssueSeverity::Warning,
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
    match previous.as_str() {
        "resolved" => matches!(change_type, "updated"),
        "partially_resolved" => matches!(change_type, "advanced" | "resolved" | "updated"),
        "active" => matches!(change_type, "advanced" | "resolved" | "updated"),
        "hinted" | "planted" => matches!(
            change_type,
            "advanced" | "revealed" | "resolved" | "updated"
        ),
        "abandoned" => matches!(change_type, "updated"),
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
        candidates,
        warnings,
        blocked_count,
        warning_count,
        valid_count,
        raw_model_text: raw.to_string(),
    }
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
    let current_entries = read_all_knowledge_entries(&project_path);
    let validation_index = build_validation_index(&current_entries);
    let existing_state = build_existing_state_context(&project_path, &current_entries);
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
      "change_type": "created|updated|moved|revealed|planted|advanced|resolved|regressed",
      "summary": "候选变化摘要",
      "before": "如正文或已有状态能证明，填写变化前状态；否则省略",
      "after": "如正文能证明，填写变化后状态；否则省略",
      "source_chapter": "{chapter_ref}",
      "evidence": "本章原文证据，必须是短摘录或精确复述",
      "confidence": 0.0
    }}
  ],
  "warnings": ["无法确定或可能冲突的事项"]
}}

要求：
- 每条候选必须有 source_chapter 和 evidence。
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

    let report = parse_state_delta_report(raw_text, &chapter_ref, Some(&validation_index));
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
    use super::*;
    use std::collections::HashMap;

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
}
