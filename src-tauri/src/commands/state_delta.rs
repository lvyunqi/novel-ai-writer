use serde::{Deserialize, Serialize};
use tauri::Emitter;

use super::character_state::read_all_character_states;
use super::common::GenericResult;
use super::knowledge::read_all_knowledge_entries;
use super::llm_shared::{
    build_chat_completion_body, build_http_client, emit_llm_debug_log, emit_llm_error,
    normalize_chat_url, LlmDebugConfig, LlmProxyConfig, DEFAULT_LLM_MAX_TOKENS,
};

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateDeltaReport {
    pub version: u32,
    pub chapter_ref: String,
    pub candidates: Vec<StateDeltaCandidate>,
    pub warnings: Vec<String>,
    pub raw_model_text: String,
}

fn truncate_chars(input: &str, limit: usize) -> String {
    input.chars().take(limit).collect()
}

fn build_existing_state_context(project_path: &str) -> String {
    let entries = read_all_knowledge_entries(project_path);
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

fn normalize_candidate(mut candidate: StateDeltaCandidate, chapter_ref: &str) -> Option<StateDeltaCandidate> {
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

    if candidate.category.is_empty()
        || candidate.name.is_empty()
        || candidate.change_type.is_empty()
        || candidate.summary.is_empty()
        || candidate.evidence.is_empty()
    {
        return None;
    }

    Some(candidate)
}

fn parse_state_delta_report(raw: &str, chapter_ref: &str) -> StateDeltaReport {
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
                            if let Some(candidate) = normalize_candidate(candidate, chapter_ref) {
                                candidates.push(candidate);
                            } else {
                                warnings.push("跳过缺少 category/name/summary/evidence 的候选变化。".to_string());
                            }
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

    StateDeltaReport {
        version: 1,
        chapter_ref: chapter_ref.to_string(),
        candidates,
        warnings,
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
    let existing_state = build_existing_state_context(&project_path);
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
    emit_llm_debug_log(&app, &debug, "request", "POST", &api_url, Some(&body), None, None, None);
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

    let report = parse_state_delta_report(raw_text, &chapter_ref);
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

        let report = parse_state_delta_report(raw, "第一卷 - 第一章");
        assert_eq!(report.version, 1);
        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].source_chapter, "第一卷 - 第一章");
        assert_eq!(report.warnings.len(), 2);
    }
}
