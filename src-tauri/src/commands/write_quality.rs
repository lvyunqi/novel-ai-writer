use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::Emitter;

use super::common::GenericResult;
use super::llm_shared::{
    build_chat_completion_body_with_capabilities, build_http_client, emit_llm_debug_log,
    emit_llm_error, normalize_chat_url, parse_token_usage_from_response, LlmDebugConfig,
    LlmProviderCapabilities, LlmProxyConfig, DEFAULT_LLM_MAX_TOKENS,
};
use super::stats::record_llm_token_usage;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum QualityStatus {
    Pass,
    Warning,
    Blocked,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum QualitySeverity {
    Warning,
    Blocked,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StoryTagState {
    NotExpected,
    Missing,
    Closed,
    Unclosed,
    ClosingWithoutOpening,
    Empty,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityIssue {
    pub code: String,
    pub severity: QualitySeverity,
    pub message: String,
    pub evidence: Option<String>,
    pub suggested_action: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityMetrics {
    pub char_count: usize,
    pub non_whitespace_chars: usize,
    pub paragraph_count: usize,
    pub story_tag_state: StoryTagState,
    pub repeated_paragraphs: usize,
    pub repeated_phrases: usize,
    pub engineering_leak_count: usize,
    pub markdown_leak_count: usize,
    pub target_words: Option<usize>,
    pub required_beats_total: usize,
    pub required_beats_missing: usize,
    pub opening_bridge_checked: bool,
    pub character_state_conflicts: usize,
    pub plot_thread_regressions: usize,
    pub timeline_order_anomalies: usize,
    pub custom_forbidden_hits: usize,
    pub garbled_text_hits: usize,
    pub replacement_char_count: usize,
    pub suspicious_control_chars: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityReport {
    pub version: u32,
    pub status: QualityStatus,
    pub issues: Vec<QualityIssue>,
    pub metrics: QualityMetrics,
    pub suggested_actions: Vec<String>,
    pub story_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiReviewIssue {
    pub code: String,
    pub severity: QualitySeverity,
    pub message: String,
    pub evidence: Option<String>,
    pub suggested_action: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiRequiredBeatCoverage {
    #[serde(default)]
    pub beat: String,
    #[serde(default)]
    pub covered: bool,
    pub evidence: Option<String>,
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AiRequiredBeatReview {
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub covered: usize,
    #[serde(default)]
    pub missing: Vec<String>,
    #[serde(default)]
    pub coverage: Vec<AiRequiredBeatCoverage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiReviewReport {
    pub version: u32,
    pub status: QualityStatus,
    pub score: u8,
    pub summary: String,
    pub issues: Vec<AiReviewIssue>,
    pub strengths: Vec<String>,
    pub suggested_actions: Vec<String>,
    #[serde(default)]
    pub required_beat_review: AiRequiredBeatReview,
}

#[derive(Debug, Clone)]
struct StoryExtraction {
    text: String,
    state: StoryTagState,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualityContext {
    pub opening_bridge_excerpt: Option<String>,
    pub required_beats: Option<Vec<String>>,
    #[serde(default)]
    pub character_states: Vec<serde_json::Value>,
    #[serde(default)]
    pub plot_threads: Vec<serde_json::Value>,
    #[serde(default)]
    pub timelines: Vec<serde_json::Value>,
    #[serde(default)]
    pub rule_config: Option<QualityRuleConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualityRuleConfig {
    pub ai_flavor_check_enabled: Option<bool>,
    #[serde(default)]
    pub ai_flavor_terms: Vec<String>,
    #[serde(default)]
    pub forbidden_terms: Vec<String>,
    #[serde(default)]
    pub blocked_rule_codes: Vec<String>,
    #[serde(default)]
    pub warning_rule_codes: Vec<String>,
    pub min_target_ratio: Option<f64>,
    pub short_output_block_chars: Option<usize>,
    pub short_output_warn_chars: Option<usize>,
}

fn make_issue(
    code: &str,
    severity: QualitySeverity,
    message: &str,
    evidence: Option<String>,
    suggested_action: &str,
) -> QualityIssue {
    QualityIssue {
        code: code.to_string(),
        severity,
        message: message.to_string(),
        evidence: evidence.map(|s| truncate_chars(&s, 160)),
        suggested_action: Some(suggested_action.to_string()),
    }
}

fn truncate_chars(input: &str, limit: usize) -> String {
    let mut output = String::new();
    for (idx, ch) in input.chars().enumerate() {
        if idx >= limit {
            output.push_str("...");
            return output;
        }
        output.push(ch);
    }
    output
}

/// 从模型原始输出中抽取 `<story>` 内正文；标签不可靠时返回可读兜底文本。
fn extract_story_text(raw: &str, expect_story_tags: bool) -> StoryExtraction {
    if !expect_story_tags {
        return StoryExtraction {
            text: raw.trim().to_string(),
            state: StoryTagState::NotExpected,
        };
    }

    let lower = raw.to_ascii_lowercase();
    let open = lower.find("<story>");
    let close = lower.find("</story>");

    match (open, close) {
        (Some(open_idx), Some(close_idx)) if close_idx > open_idx => {
            let start = open_idx + "<story>".len();
            let text = raw[start..close_idx].trim().to_string();
            StoryExtraction {
                state: if text.is_empty() {
                    StoryTagState::Empty
                } else {
                    StoryTagState::Closed
                },
                text,
            }
        }
        (Some(open_idx), Some(_)) => StoryExtraction {
            text: raw[open_idx + "<story>".len()..].trim().to_string(),
            state: StoryTagState::ClosingWithoutOpening,
        },
        (Some(open_idx), None) => StoryExtraction {
            text: raw[open_idx + "<story>".len()..].trim().to_string(),
            state: StoryTagState::Unclosed,
        },
        (None, Some(_)) => StoryExtraction {
            text: raw.trim().to_string(),
            state: StoryTagState::ClosingWithoutOpening,
        },
        (None, None) => StoryExtraction {
            text: raw.trim().to_string(),
            state: StoryTagState::Missing,
        },
    }
}

fn normalize_for_repeat(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
}

fn normalize_text(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_alphanumeric() || is_cjk(*c))
        .collect::<String>()
        .to_lowercase()
}

fn normalized_contains(text: &str, needle: &str) -> bool {
    let needle = normalize_text(needle);
    !needle.is_empty() && text.contains(&needle)
}

fn json_string<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(|item| item.as_str())
}

fn nested_value<'a>(value: &'a serde_json::Value, path: &[&str]) -> Option<&'a serde_json::Value> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    Some(current)
}

fn nested_string(value: &serde_json::Value, path: &[&str]) -> Option<String> {
    nested_value(value, path)
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
}

fn issue_code_set(codes: &[String]) -> Vec<String> {
    codes
        .iter()
        .flat_map(|line| line.split(&[',', '，', '\n', '\r'][..]))
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF
    )
}

fn cjk_chunks(input: &str, chunk_len: usize) -> Vec<String> {
    let normalized = normalize_text(input);
    let chars: Vec<char> = normalized.chars().collect();
    if chars.len() < chunk_len {
        return Vec::new();
    }
    chars
        .windows(chunk_len)
        .map(|window| window.iter().collect::<String>())
        .collect()
}

fn unique_keywords(input: &str, min_len: usize, max_items: usize) -> Vec<String> {
    let mut keywords = Vec::new();
    let mut current = String::new();
    for ch in input.chars() {
        if ch.is_alphanumeric() || is_cjk(ch) {
            current.push(ch);
        } else if !current.is_empty() {
            push_keyword(&mut keywords, &current, min_len, max_items);
            current.clear();
        }
    }
    if !current.is_empty() {
        push_keyword(&mut keywords, &current, min_len, max_items);
    }
    keywords
}

fn push_keyword(keywords: &mut Vec<String>, raw: &str, min_len: usize, max_items: usize) {
    let keyword = raw.trim().to_lowercase();
    if keyword.chars().count() < min_len {
        return;
    }
    if keywords.iter().any(|existing| existing == &keyword) {
        return;
    }
    keywords.push(keyword);
    if keywords.len() > max_items {
        keywords.remove(0);
    }
}

fn split_paragraphs(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn first_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn last_chars(text: &str, max_chars: usize) -> String {
    text.chars()
        .rev()
        .take(max_chars)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn recent_tail_blocks(text: &str, max_blocks: usize) -> Vec<String> {
    let mut blocks = split_paragraphs(text);
    if blocks.len() > max_blocks {
        blocks = blocks.split_off(blocks.len() - max_blocks);
    }
    blocks
}

fn starts_with_scene_reset(opening: &str) -> bool {
    let first: String = opening.chars().take(48).collect();
    let trimmed = first.trim_start();
    if trimmed.starts_with('“') || trimmed.starts_with('"') {
        return false;
    }
    [
        "海风", "夜色", "晨光", "阳光", "天光", "暮色", "月光", "风声", "雨声", "沙滩", "甲板",
        "山风", "街上", "城中", "天空", "远处", "岛上",
    ]
    .iter()
    .any(|pattern| trimmed.starts_with(pattern))
}

fn opening_replays_tail(opening: &str, tail: &str) -> Option<String> {
    let normalized_opening = normalize_text(opening);
    if normalized_opening.is_empty() {
        return None;
    }

    for block in recent_tail_blocks(tail, 5).into_iter().rev() {
        let normalized_block = normalize_text(&block);
        if normalized_block.chars().count() >= 28 && normalized_opening.contains(&normalized_block)
        {
            return Some(block);
        }
        let repeated_long_chunks = cjk_chunks(&block, 14)
            .into_iter()
            .filter(|chunk| normalized_opening.contains(chunk.as_str()))
            .take(3)
            .count();
        if repeated_long_chunks >= 2 {
            return Some(block);
        }
    }

    None
}

fn looks_like_time_marker(text: &str) -> bool {
    [
        "明天",
        "明日",
        "今晚",
        "今夜",
        "下午",
        "上午",
        "清晨",
        "天亮",
        "入夜",
        "夜里",
        "翌日",
        "第二天",
        "次日",
        "到时候",
        "等天亮",
        "等入夜",
    ]
    .iter()
    .any(|marker| text.contains(marker))
}

fn looks_like_destination_plan(text: &str) -> bool {
    let normalized = normalize_text(text);
    if normalized.chars().count() < 6 {
        return false;
    }

    let action_hit = [
        "去",
        "前往",
        "赶往",
        "进入",
        "潜入",
        "调查",
        "探查",
        "查清",
        "查一查",
        "见",
        "找",
        "盯",
        "守",
        "等",
    ]
    .iter()
    .any(|word| text.contains(word));
    let place_hit = [
        "宅", "院", "楼", "阁", "庙", "巷", "码头", "官道", "废宅", "城西", "城东", "城南", "城北",
        "水闸", "客栈", "府", "山", "岛", "船", "井", "祠", "塔", "殿",
    ]
    .iter()
    .any(|word| text.contains(word));

    action_hit && place_hit
}

fn detect_mechanical_ending_plan(text: &str, issues: &mut Vec<QualityIssue>) -> bool {
    let tail_blocks = recent_tail_blocks(text, 4);
    if tail_blocks.len() < 2 {
        return false;
    }

    let tail = tail_blocks.join("\n");
    let compact_tail = normalize_text(&tail);
    if compact_tail.chars().count() < 24 {
        return false;
    }

    let last_block = tail_blocks.last().map(String::as_str).unwrap_or_default();
    let last_two = tail_blocks
        .iter()
        .rev()
        .take(2)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join("\n");

    let has_time_marker = looks_like_time_marker(&tail);
    let last_block_is_plan = looks_like_destination_plan(last_block);
    let last_two_is_plan = looks_like_destination_plan(&last_two);
    let final_block_has_pressure = [
        "忽然", "突然", "传来", "响", "青光", "火光", "灯火", "血", "影", "睁开", "逼近", "发烫",
        "亮起", "裂开", "落下", "敲", "推开", "扣住", "风声", "脚步", "呼吸",
    ]
    .iter()
    .any(|word| last_block.contains(word));
    let short_schedule_close = last_block.chars().count() <= 28 && last_block_is_plan;
    let dry_schedule_pair = has_time_marker && last_two_is_plan && !final_block_has_pressure;

    if !short_schedule_close && !dry_schedule_pair {
        return false;
    }

    issues.push(make_issue(
        "mechanical_ending_plan",
        QualitySeverity::Warning,
        "章尾像行动备忘录或下一章任务提示，缺少现场里的戏剧变化、压力或新信息。",
        Some(truncate_chars(&tail, 180)),
        "把结尾改成正在发生的动作、信息显露、外部压力逼近或人物不可逆选择；计划可以保留，但最后一句不要停在“明天/下午去某地”。",
    ));
    true
}

fn count_repeated_paragraphs(paragraphs: &[String], issues: &mut Vec<QualityIssue>) -> usize {
    let mut counts: HashMap<String, (usize, String)> = HashMap::new();
    for paragraph in paragraphs {
        let normalized = normalize_for_repeat(paragraph);
        if normalized.chars().count() < 24 {
            continue;
        }
        let entry = counts
            .entry(normalized)
            .or_insert_with(|| (0, paragraph.clone()));
        entry.0 += 1;
    }

    let mut repeated = 0;
    for (_key, (count, example)) in counts {
        if count >= 2 {
            repeated += count - 1;
            let severity = if count >= 3 {
                QualitySeverity::Blocked
            } else {
                QualitySeverity::Warning
            };
            issues.push(make_issue(
                "repeated_paragraph",
                severity,
                &format!("检测到同一段落重复出现 {} 次。", count),
                Some(example),
                "删除重复段落，或重新生成本章中后段。",
            ));
        }
    }
    repeated
}

fn count_repeated_phrases(text: &str, issues: &mut Vec<QualityIssue>) -> usize {
    let normalized = normalize_for_repeat(text);
    let chars: Vec<char> = normalized.chars().collect();
    if chars.len() < 120 {
        return 0;
    }

    let phrase_len = 18;
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut index = 0;
    while index + phrase_len <= chars.len() {
        let phrase: String = chars[index..index + phrase_len].iter().collect();
        *counts.entry(phrase).or_insert(0) += 1;
        index += phrase_len;
    }

    let mut repeated = 0;
    for (phrase, count) in counts {
        if count >= 4 {
            repeated += count - 1;
            issues.push(make_issue(
                "repeated_phrase_loop",
                QualitySeverity::Blocked,
                &format!("检测到疑似循环复读短语，重复 {} 次。", count),
                Some(phrase),
                "检查模型是否截断或陷入循环，建议降低温度后重新生成。",
            ));
        }
    }
    repeated
}

fn detect_engineering_leaks(
    text: &str,
    issues: &mut Vec<QualityIssue>,
    rules: Option<&QualityRuleConfig>,
) -> usize {
    let engineering_terms = [
        "think_out_loud",
        "prepare_chapter_context",
        "chapter_contract",
        "opening_bridge",
        "required_beats",
        "context_gaps",
        "tool_call",
        "工具调用",
        "上下文包",
        "系统提示",
        "用户提示",
        "提示词",
        "prompt",
        "token",
    ];

    let lower = text.to_lowercase();
    let mut matches = Vec::new();
    for term in engineering_terms {
        if lower.contains(&term.to_lowercase()) {
            matches.push(term);
        }
    }

    if !matches.is_empty() {
        issues.push(make_issue(
            "engineering_term_leak",
            QualitySeverity::Warning,
            "正文中疑似混入工具名、提示词或模型自述。",
            Some(matches.join("，")),
            "删除工程说明和模型自述，只保留小说正文。",
        ));
    }

    let mut leak_count = matches.len();
    let ai_flavor_enabled = rules
        .and_then(|rule| rule.ai_flavor_check_enabled)
        .unwrap_or(true);
    if ai_flavor_enabled {
        let configured_terms = rules
            .map(|rule| {
                rule.ai_flavor_terms
                    .iter()
                    .map(|term| term.trim())
                    .filter(|term| !term.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let ai_terms = if configured_terms.is_empty() {
            vec!["作为ai", "作为 ai", "语言模型", "我将根据", "以下是"]
        } else {
            configured_terms
        };
        let mut ai_matches = Vec::new();
        for term in ai_terms {
            if lower.contains(&term.to_lowercase()) {
                ai_matches.push(term.to_string());
            }
        }
        if !ai_matches.is_empty() {
            leak_count += ai_matches.len();
            issues.push(make_issue(
                "ai_flavor_phrase",
                QualitySeverity::Warning,
                "正文中疑似出现 AI 味句式或模型自述。",
                Some(ai_matches.join("，")),
                "按需要在设置页调整 AI 味句式列表，或删除模型自述口吻。",
            ));
        }
    }

    leak_count
}

fn detect_markdown_or_json_leaks(text: &str, issues: &mut Vec<QualityIssue>) -> usize {
    let mut leaks = Vec::new();
    let trimmed = text.trim_start();

    if trimmed.starts_with("```") || text.contains("```json") {
        leaks.push("代码围栏");
    }
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        leaks.push("JSON 起始符");
    }
    if text.lines().take(8).any(|line| {
        let line = line.trim_start();
        line.starts_with("# ") || line.starts_with("## ") || line.starts_with("- ")
    }) {
        leaks.push("Markdown 标题/列表");
    }
    if text.contains("<story>") || text.contains("</story>") {
        leaks.push("正文残留 story 标签");
    }

    if !leaks.is_empty() {
        issues.push(make_issue(
            "markdown_or_json_leak",
            QualitySeverity::Warning,
            "正文中疑似残留 Markdown、JSON 或标签结构。",
            Some(leaks.join("，")),
            "清理格式化残留后再保存，避免把报告文本当作正文。",
        ));
    }

    leaks.len()
}

fn excerpt_around_byte(text: &str, byte_idx: usize, radius_chars: usize) -> String {
    let start = text[..byte_idx]
        .char_indices()
        .rev()
        .nth(radius_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(0);
    let end = text[byte_idx..]
        .char_indices()
        .nth(radius_chars)
        .map(|(idx, _)| byte_idx + idx)
        .unwrap_or(text.len());
    truncate_chars(text[start..end].trim(), 160)
}

fn detect_garbled_text(text: &str, issues: &mut Vec<QualityIssue>) -> (usize, usize, usize) {
    let mut first_hit: Option<usize> = None;
    let mut replacement_char_count = 0usize;
    let mut suspicious_control_chars = 0usize;
    let mut marker_hits = 0usize;

    for (idx, ch) in text.char_indices() {
        if ch == '\u{FFFD}' {
            replacement_char_count += 1;
            first_hit = first_hit.or(Some(idx));
        } else if ch.is_control() && !matches!(ch, '\n' | '\r' | '\t') {
            suspicious_control_chars += 1;
            first_hit = first_hit.or(Some(idx));
        }
    }

    for marker in ["锟斤拷", "锟斤", "ï¿½", "ï¿", "â€™", "â€œ", "â€"] {
        for (idx, _) in text.match_indices(marker) {
            marker_hits += 1;
            first_hit = Some(first_hit.map_or(idx, |old| old.min(idx)));
        }
    }

    let total_hits = replacement_char_count + suspicious_control_chars + marker_hits;
    if total_hits > 0 {
        issues.push(make_issue(
            "garbled_text",
            QualitySeverity::Blocked,
            "正文包含疑似编码损坏或乱码符号，可能来自流式解码截断、网关返回异常或模型输出污染。",
            first_hit.map(|idx| excerpt_around_byte(text, idx, 48)),
            "请先按质检修复或重新生成；若反复出现，请开启调试日志检查模型网关是否返回非 UTF-8 或损坏流。",
        ));
    }

    (total_hits, replacement_char_count, suspicious_control_chars)
}

fn detect_opening_bridge_gap(
    text: &str,
    context: Option<&QualityContext>,
    issues: &mut Vec<QualityIssue>,
) -> bool {
    let Some(excerpt) = context
        .and_then(|ctx| ctx.opening_bridge_excerpt.as_deref())
        .map(str::trim)
        .filter(|s| s.chars().count() >= 20)
    else {
        return false;
    };

    let opening = first_chars(text, 420);
    let normalized_opening = normalize_text(&opening);
    if normalized_opening.is_empty() {
        return true;
    }

    let tail = last_chars(excerpt, 320);
    if let Some(replayed) = opening_replays_tail(&opening, &tail) {
        issues.push(make_issue(
            "opening_bridge_recap",
            QualitySeverity::Warning,
            "本章开头疑似复述上一章尾段，读感可能像重新开场而不是翻页续写。",
            Some(truncate_chars(&replayed, 180)),
            "保留上一章造成的结果或人物反应，删去重复的环境、站位、物件状态和人物介绍。",
        ));
    }

    let keywords = unique_keywords(&tail, 2, 18);
    let matched_keywords = keywords
        .iter()
        .filter(|keyword| normalized_opening.contains(keyword.as_str()))
        .count();
    let chunk_matched = cjk_chunks(&tail, 6)
        .into_iter()
        .any(|chunk| normalized_opening.contains(&chunk));

    if matched_keywords == 0 && !chunk_matched && starts_with_scene_reset(&opening) {
        issues.push(make_issue(
            "opening_bridge_missing",
            QualitySeverity::Warning,
            "本章开头像重新铺场，缺少上一章动作结果、人物反应或未完成问题的直接承接。",
            Some(truncate_chars(excerpt, 160)),
            "让第一段承接上一章最后动作造成的结果或人物即时反应；环境描写只保留新变化，避免重置镜头。",
        ));
    }

    true
}

fn beat_appears_in_text(beat: &str, normalized_text: &str) -> bool {
    let normalized_beat = normalize_text(beat);
    if normalized_beat.chars().count() < 4 {
        return true;
    }
    if normalized_text.contains(&normalized_beat) {
        return true;
    }

    let keywords = unique_keywords(beat, 2, 16);
    let matched_keywords = keywords
        .iter()
        .filter(|keyword| normalized_text.contains(keyword.as_str()))
        .count();
    if keywords.len() >= 3 && matched_keywords >= 2 {
        return true;
    }

    cjk_chunks(beat, 6)
        .into_iter()
        .any(|chunk| normalized_text.contains(&chunk))
}

fn split_labeled_required_beat(line: &str) -> Option<(String, String)> {
    let (label, value) = line.split_once('：').or_else(|| line.split_once(':'))?;
    let label = label.trim().to_lowercase();
    let value = value.trim().to_string();
    if label.is_empty() || value.is_empty() {
        return None;
    }
    Some((label, value))
}

fn split_required_beat_items(value: &str) -> Vec<String> {
    value
        .split(|c| matches!(c, '；' | ';'))
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn is_required_beat_label(label: &str) -> bool {
    [
        "关键事件",
        "必写点",
        "必写剧情",
        "剧情点",
        "key_events",
        "required_beats",
        "required beats",
    ]
    .iter()
    .any(|prefix| label.contains(prefix))
}

fn is_required_beat_metadata_label(label: &str) -> bool {
    [
        "初始化锚点",
        "章节功能",
        "场景功能",
        "章尾钩子",
        "结尾钩子",
        "连续性说明",
        "衔接说明",
        "本章禁写",
        "禁写事项",
        "禁止事项",
        "不能写",
        "约束",
        "scene_function",
        "chapter_role",
        "ending_hook",
        "continuity_note",
        "forbidden_moves",
    ]
    .iter()
    .any(|prefix| label.contains(prefix))
}

/// 质检只检查剧情事件级必写点；章节功能、钩子、禁写项属于契约元数据，不作为缺失事件判断。
pub(super) fn normalize_required_beats_for_quality(items: &[String]) -> Vec<String> {
    let mut beats = Vec::new();
    for item in items {
        for line in item.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if let Some((label, value)) = split_labeled_required_beat(line) {
                if is_required_beat_label(&label) {
                    beats.extend(split_required_beat_items(&value));
                } else if !is_required_beat_metadata_label(&label) {
                    beats.push(line.to_string());
                }
            } else {
                beats.extend(split_required_beat_items(line));
            }
        }
    }
    beats
        .into_iter()
        .filter(|beat| !beat.trim().is_empty())
        .collect()
}

fn detect_missing_required_beats(
    text: &str,
    context: Option<&QualityContext>,
    issues: &mut Vec<QualityIssue>,
) -> (usize, usize) {
    let beats = context
        .and_then(|ctx| ctx.required_beats.as_ref())
        .map(|items| {
            items
                .iter()
                .map(|item| item.trim())
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut beats = normalize_required_beats_for_quality(&beats);
    // An explicit literal is independent of semantic coverage. A later
    // semantic review must not dismiss a missing name as a paraphrase.
    let mut literals = Vec::new();
    beats.retain(|beat| {
        let Some((label, value)) = split_labeled_required_beat(beat) else {
            return true;
        };
        if label != "原词" {
            return true;
        }
        if !literals.contains(&value) {
            if !text.contains(&value) {
                issues.push(make_issue(
                    "missing_original_phrase",
                    QualitySeverity::Warning,
                    "正文缺少作者指定的原词。",
                    Some(value.clone()),
                    "在相应情节逐字保留指定原词，包括大小写与标点。",
                ));
            }
            literals.push(value);
        }
        false
    });

    if beats.is_empty() {
        return (0, 0);
    }

    let normalized_text = normalize_text(text);
    let missing = beats
        .iter()
        .filter(|beat| !beat_appears_in_text(beat, &normalized_text))
        .cloned()
        .collect::<Vec<_>>();

    if !missing.is_empty() {
        issues.push(make_issue(
            "required_beats_missing",
            QualitySeverity::Warning,
            "本章可能没有覆盖部分必写剧情点。",
            Some(missing.join("；")),
            "逐条确认缺失剧情点；同义改写可忽略，确实缺失时请补写后重新质检。",
        ));
    }

    (beats.len(), missing.len())
}

fn detect_custom_forbidden_terms(
    text: &str,
    issues: &mut Vec<QualityIssue>,
    rules: Option<&QualityRuleConfig>,
) -> usize {
    let Some(rules) = rules else {
        return 0;
    };
    let lower = text.to_lowercase();
    let hits = rules
        .forbidden_terms
        .iter()
        .map(|term| term.trim())
        .filter(|term| !term.is_empty())
        .filter(|term| lower.contains(&term.to_lowercase()))
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();

    if !hits.is_empty() {
        issues.push(make_issue(
            "custom_forbidden_phrase",
            QualitySeverity::Warning,
            "正文命中用户配置的禁用词或禁用句式。",
            Some(hits.join("，")),
            "在设置页调整禁用词，或替换正文中的对应表达。",
        ));
    }

    hits.len()
}

fn detect_character_state_conflicts(
    text: &str,
    context: Option<&QualityContext>,
    issues: &mut Vec<QualityIssue>,
) -> usize {
    let Some(context) = context else {
        return 0;
    };
    let normalized = normalize_text(text);
    let mut conflicts = 0;

    for character in &context.character_states {
        let name = nested_string(character, &["profile", "name"])
            .or_else(|| json_string(character, "name").map(ToOwned::to_owned))
            .unwrap_or_default();
        if name.is_empty() || !normalized_contains(&normalized, &name) {
            continue;
        }

        if let Some(location) = nested_string(character, &["latest_state", "snapshot", "location"])
        {
            let negated_location = [
                format!("不在{}", location),
                format!("并不在{}", location),
                format!("从未到过{}", location),
                format!("还没到{}", location),
                format!("没有去{}", location),
            ];
            if negated_location
                .iter()
                .any(|phrase| normalized_contains(&normalized, phrase))
            {
                conflicts += 1;
                issues.push(make_issue(
                    "character_state_conflict",
                    QualitySeverity::Blocked,
                    &format!("角色「{}」的位置与最新状态快照明显冲突。", name),
                    Some(format!("最新位置：{}", location)),
                    "检查角色状态快照或正文位置描写，确认后再写入长期记忆。",
                ));
                continue;
            }
        }

        if let Some(physical_state) =
            nested_string(character, &["latest_state", "snapshot", "physical_state"])
        {
            let death_terms = ["已死", "死亡", "身亡", "死去", "尸体"];
            if death_terms.iter().any(|term| physical_state.contains(term)) {
                let action_terms = ["开口", "说", "站起", "走", "奔", "笑", "抬手", "出剑"];
                if action_terms
                    .iter()
                    .any(|term| normalized_contains(&normalized, term))
                {
                    conflicts += 1;
                    issues.push(make_issue(
                        "character_state_conflict",
                        QualitySeverity::Blocked,
                        &format!("角色「{}」的身体状态与正文动作明显冲突。", name),
                        Some(format!("最新身体状态：{}", physical_state)),
                        "如果是回忆或幻象，请在正文中明确；否则修正角色状态或动作描写。",
                    ));
                }
            }
        }
    }

    conflicts
}

fn plot_thread_status(thread: &serde_json::Value) -> String {
    nested_string(thread, &["attributes", "status"])
        .or_else(|| json_string(thread, "status").map(ToOwned::to_owned))
        .unwrap_or_default()
}

fn detect_plot_thread_regressions(
    text: &str,
    context: Option<&QualityContext>,
    issues: &mut Vec<QualityIssue>,
) -> usize {
    let Some(context) = context else {
        return 0;
    };
    let normalized = normalize_text(text);
    let mut regressions = 0;

    for thread in &context.plot_threads {
        let status = plot_thread_status(thread);
        if !matches!(status.as_str(), "resolved" | "partially_resolved") {
            continue;
        }
        let name = json_string(thread, "name").unwrap_or("伏笔");
        let description = json_string(thread, "description").unwrap_or("");
        let anchors = unique_keywords(&format!("{} {}", name, description), 2, 8);
        if anchors.is_empty() || !anchors.iter().any(|anchor| normalized.contains(anchor)) {
            continue;
        }
        let regression_terms = [
            "仍未解开",
            "尚未揭开",
            "还没有答案",
            "再次成谜",
            "毫无头绪",
            "无人知道",
        ];
        if regression_terms
            .iter()
            .any(|term| normalized_contains(&normalized, term))
        {
            regressions += 1;
            issues.push(make_issue(
                "plot_thread_regression",
                QualitySeverity::Blocked,
                &format!("伏笔「{}」疑似从已解决状态倒退为未解决。", name),
                Some(format!("当前伏笔状态：{}", status)),
                "核对伏笔状态；如是新层级谜团，请在状态更新中创建新伏笔而不是回滚旧伏笔。",
            ));
        }
    }

    regressions
}

fn timeline_order(entry: &serde_json::Value) -> Option<i64> {
    nested_value(entry, &["attributes", "event_order"])
        .and_then(|value| value.as_i64())
        .or_else(|| {
            nested_value(entry, &["attributes", "chapter_order"]).and_then(|value| value.as_i64())
        })
}

fn timeline_anchors(entry: &serde_json::Value) -> Vec<String> {
    let name = json_string(entry, "name").unwrap_or("");
    let description = json_string(entry, "description").unwrap_or("");
    let mut anchors = Vec::new();
    for value in [name, description] {
        let normalized = normalize_text(value);
        if normalized.chars().count() >= 2 && !anchors.iter().any(|item| item == &normalized) {
            anchors.push(normalized);
        }
        for chunk in cjk_chunks(value, 4) {
            if !anchors.iter().any(|item| item == &chunk) {
                anchors.push(chunk);
            }
        }
    }
    anchors
}

fn detect_timeline_order_anomalies(
    text: &str,
    context: Option<&QualityContext>,
    issues: &mut Vec<QualityIssue>,
) -> usize {
    let Some(context) = context else {
        return 0;
    };
    let normalized = normalize_text(text);
    let mut mentioned = context
        .timelines
        .iter()
        .filter_map(|entry| {
            let order = timeline_order(entry)?;
            let (_, position) = timeline_anchors(entry)
                .into_iter()
                .filter_map(|anchor| normalized.find(&anchor).map(|position| (anchor, position)))
                .min_by_key(|(_, position)| *position)?;
            Some((
                order,
                position,
                json_string(entry, "name").unwrap_or("时间线事件"),
            ))
        })
        .collect::<Vec<_>>();
    mentioned.sort_by_key(|(_, position, _)| *position);

    let mut anomalies = 0;
    for pair in mentioned.windows(2) {
        let (left_order, _, left_name) = pair[0];
        let (right_order, _, right_name) = pair[1];
        if left_order > right_order {
            anomalies += 1;
            issues.push(make_issue(
                "timeline_order_anomaly",
                QualitySeverity::Warning,
                "正文提及的时间线事件顺序疑似与已知事件顺序相反。",
                Some(format!(
                    "正文先出现「{}」(order={})，后出现「{}」(order={})",
                    left_name, left_order, right_name, right_order
                )),
                "如果是倒叙请确认表达清楚；否则调整事件先后或时间线状态。",
            ));
            break;
        }
    }

    anomalies
}

fn check_finish_reason(finish_reason: Option<&str>, issues: &mut Vec<QualityIssue>) {
    let Some(reason) = finish_reason.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if matches!(reason, "ok" | "stop" | "end_turn") {
        return;
    }

    let severity = if reason.contains("length") || reason.contains("content_filter") {
        QualitySeverity::Blocked
    } else {
        QualitySeverity::Warning
    };
    issues.push(make_issue(
        "abnormal_finish_reason",
        severity,
        "模型流式输出结束原因异常，可能存在截断或安全过滤。",
        Some(reason.to_string()),
        "查看调试日志中的 finish_reason，必要时提高输出上限或重新生成。",
    ));
}

fn dedupe_actions(issues: &[QualityIssue]) -> Vec<String> {
    let mut actions = Vec::new();
    for issue in issues {
        if let Some(action) = &issue.suggested_action {
            if !actions.iter().any(|existing| existing == action) {
                actions.push(action.clone());
            }
        }
    }
    actions
}

fn status_from_issues(issues: &[QualityIssue]) -> QualityStatus {
    if issues
        .iter()
        .any(|issue| issue.severity == QualitySeverity::Blocked)
    {
        QualityStatus::Blocked
    } else if issues.is_empty() {
        QualityStatus::Pass
    } else {
        QualityStatus::Warning
    }
}

fn apply_rule_severity_overrides(issues: &mut [QualityIssue], rules: Option<&QualityRuleConfig>) {
    let Some(rules) = rules else {
        return;
    };
    let blocked = issue_code_set(&rules.blocked_rule_codes);
    let warning = issue_code_set(&rules.warning_rule_codes);
    for issue in issues {
        if blocked.iter().any(|code| code == &issue.code) {
            issue.severity = QualitySeverity::Blocked;
        } else if warning.iter().any(|code| code == &issue.code) {
            issue.severity = QualitySeverity::Warning;
        }
    }
}

/// 对写作输出做本地确定性质检，避免空白、截断、复读和工程提示污染正文。
pub fn analyze_write_quality(
    content: &str,
    raw_content: Option<&str>,
    target_words: Option<usize>,
    expect_story_tags: bool,
    finish_reason: Option<&str>,
    context: Option<&QualityContext>,
) -> QualityReport {
    let raw = raw_content.unwrap_or(content);
    let extraction = extract_story_text(raw, expect_story_tags);
    let rules = context.and_then(|value| value.rule_config.as_ref());
    let story_text = if expect_story_tags {
        extraction.text.trim().to_string()
    } else {
        content.trim().to_string()
    };
    let check_text = if !story_text.is_empty() {
        story_text.as_str()
    } else {
        content.trim()
    };

    let paragraphs = split_paragraphs(check_text);
    let char_count = check_text.chars().count();
    let non_whitespace_chars = check_text.chars().filter(|c| !c.is_whitespace()).count();
    let mut issues = Vec::new();

    match extraction.state {
        StoryTagState::Missing if expect_story_tags => {
            issues.push(make_issue(
                "story_tag_missing",
                QualitySeverity::Warning,
                "模型原始输出缺少 <story> 标签，系统已尝试按纯正文兜底解析。",
                Some(truncate_chars(raw.trim(), 160)),
                "建议重试生成或手动确认正文边界。",
            ));
        }
        StoryTagState::Unclosed => {
            issues.push(make_issue(
                "story_tag_unclosed",
                QualitySeverity::Blocked,
                "模型原始输出有 <story> 但没有闭合 </story>，正文可能被截断。",
                Some(truncate_chars(raw.trim(), 160)),
                "提高 maxTokens 或重新生成，确认正文完整闭合后再写入长期记忆。",
            ));
        }
        StoryTagState::ClosingWithoutOpening => {
            issues.push(make_issue(
                "story_tag_malformed",
                QualitySeverity::Blocked,
                "模型原始输出的 <story> 标签顺序异常，正文边界不可信。",
                Some(truncate_chars(raw.trim(), 160)),
                "查看原始输出并手动修复正文边界，或重新生成。",
            ));
        }
        StoryTagState::Empty => {
            issues.push(make_issue(
                "story_tag_empty",
                QualitySeverity::Blocked,
                "<story> 标签内没有可用正文。",
                None,
                "重新生成本章，或手动补写正文后再保存。",
            ));
        }
        _ => {}
    }

    let short_block_chars = rules
        .and_then(|rule| rule.short_output_block_chars)
        .unwrap_or(200);
    let short_warn_chars = rules
        .and_then(|rule| rule.short_output_warn_chars)
        .unwrap_or(600);

    if non_whitespace_chars == 0 {
        issues.push(make_issue(
            "empty_output",
            QualitySeverity::Blocked,
            "正文为空，无法保存为有效章节。",
            None,
            "重新生成或手动写入正文。",
        ));
    } else if short_block_chars > 0 && non_whitespace_chars < short_block_chars {
        issues.push(make_issue(
            "too_short_output",
            QualitySeverity::Blocked,
            "正文过短，通常意味着模型中断或解析失败。",
            Some(format!("当前有效字数：{}", non_whitespace_chars)),
            "查看原始输出和调试日志，确认是否被截断。",
        ));
    } else if short_warn_chars > 0 && non_whitespace_chars < short_warn_chars {
        issues.push(make_issue(
            "short_output_warning",
            QualitySeverity::Warning,
            "正文明显偏短，可能不足以构成完整章节。",
            Some(format!("当前有效字数：{}", non_whitespace_chars)),
            "如这是短章可以忽略，否则建议补写或重新生成。",
        ));
    }

    if let Some(target) = target_words.filter(|v| *v > 0) {
        let min_target_ratio = rules
            .and_then(|rule| rule.min_target_ratio)
            .unwrap_or(0.65)
            .clamp(0.1, 1.0);
        let minimum = ((target as f64) * min_target_ratio).round() as usize;
        if minimum > 0 && non_whitespace_chars > 0 && non_whitespace_chars < minimum {
            issues.push(make_issue(
                "below_target_words",
                QualitySeverity::Warning,
                &format!("正文低于本章目标字数的 {:.0}%。", min_target_ratio * 100.0),
                Some(format!(
                    "目标：{}，当前有效字数：{}",
                    target, non_whitespace_chars
                )),
                "确认是否接受短章，或继续补写到目标篇幅附近。",
            ));
        }
    }

    check_finish_reason(finish_reason, &mut issues);
    let repeated_paragraphs = count_repeated_paragraphs(&paragraphs, &mut issues);
    let repeated_phrases = count_repeated_phrases(check_text, &mut issues);
    let engineering_leak_count = detect_engineering_leaks(check_text, &mut issues, rules);
    let markdown_leak_count = detect_markdown_or_json_leaks(check_text, &mut issues);
    let (garbled_text_hits, replacement_char_count, suspicious_control_chars) =
        detect_garbled_text(check_text, &mut issues);
    let custom_forbidden_hits = detect_custom_forbidden_terms(check_text, &mut issues, rules);
    let opening_bridge_checked = detect_opening_bridge_gap(check_text, context, &mut issues);
    detect_mechanical_ending_plan(check_text, &mut issues);
    let (required_beats_total, required_beats_missing) =
        detect_missing_required_beats(check_text, context, &mut issues);
    let character_state_conflicts =
        detect_character_state_conflicts(check_text, context, &mut issues);
    let plot_thread_regressions = detect_plot_thread_regressions(check_text, context, &mut issues);
    let timeline_order_anomalies =
        detect_timeline_order_anomalies(check_text, context, &mut issues);
    apply_rule_severity_overrides(&mut issues, rules);
    let status = status_from_issues(&issues);
    let suggested_actions = dedupe_actions(&issues);

    QualityReport {
        version: 1,
        status,
        issues,
        metrics: QualityMetrics {
            char_count,
            non_whitespace_chars,
            paragraph_count: paragraphs.len(),
            story_tag_state: extraction.state,
            repeated_paragraphs,
            repeated_phrases,
            engineering_leak_count,
            markdown_leak_count,
            target_words,
            required_beats_total,
            required_beats_missing,
            opening_bridge_checked,
            character_state_conflicts,
            plot_thread_regressions,
            timeline_order_anomalies,
            custom_forbidden_hits,
            garbled_text_hits,
            replacement_char_count,
            suspicious_control_chars,
        },
        suggested_actions,
        story_text: if story_text.is_empty() {
            None
        } else {
            Some(story_text)
        },
    }
}

/// Tauri 命令：返回可序列化的写作质检报告，前端用于生成后展示和保存前兜底检查。
#[tauri::command]
pub async fn check_write_quality(
    content: String,
    raw_content: Option<String>,
    target_words: Option<usize>,
    expect_story_tags: Option<bool>,
    finish_reason: Option<String>,
    quality_context: Option<QualityContext>,
) -> Result<GenericResult, String> {
    let report = analyze_write_quality(
        &content,
        raw_content.as_deref(),
        target_words,
        expect_story_tags.unwrap_or(false),
        finish_reason.as_deref(),
        quality_context.as_ref(),
    );

    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string())),
        error: None,
    })
}

fn trim_for_ai_review(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let head_limit = max_chars / 2;
    let tail_limit = max_chars.saturating_sub(head_limit);
    let head: String = input.chars().take(head_limit).collect();
    let tail_vec: Vec<char> = input.chars().rev().take(tail_limit).collect();
    let tail: String = tail_vec.into_iter().rev().collect();
    format!(
        "{}\n\n[中间内容因 AI 复检预算被截断，保留首尾用于判断开篇承接和结尾钩子]\n\n{}",
        head, tail
    )
}

fn ai_review_json_schema_hint() -> &'static str {
    r#"{
  "status": "pass|warning|blocked",
  "score": 0-100,
  "summary": "一句话总评",
  "issues": [
    {
      "code": "coherence|character_motivation|style_drift|pacing|required_beat_shallow|logic_gap|emotion_flat|continuity_risk|other",
      "severity": "warning|blocked",
      "message": "问题描述",
      "evidence": "引用或概述正文中的短证据",
      "suggested_action": "可执行修改建议"
    }
  ],
  "strengths": ["本章已经做得好的点"],
  "suggested_actions": ["按优先级排列的修订动作"],
  "required_beat_review": {
    "total": 0,
    "covered": 0,
    "missing": ["语义上仍未写成有效场景的必写点"],
    "coverage": [
      {
        "beat": "必写点原文",
        "covered": true,
        "evidence": "正文中的语义证据",
        "comment": "简短判断"
      }
    ]
  }
}"#
}

fn compact_quality_context(context: Option<&QualityContext>) -> serde_json::Value {
    let Some(context) = context else {
        return serde_json::Value::Null;
    };
    serde_json::json!({
        "opening_bridge_excerpt": context.opening_bridge_excerpt,
        "required_beats": context.required_beats,
        "character_states": context.character_states.iter().take(12).collect::<Vec<_>>(),
        "plot_threads": context.plot_threads.iter().take(12).collect::<Vec<_>>(),
        "timelines": context.timelines.iter().take(20).collect::<Vec<_>>(),
    })
}

fn build_ai_review_prompt(
    content: &str,
    local_report: &QualityReport,
    context: Option<&QualityContext>,
) -> String {
    let garbled_review_rule = "额外硬性检查：必须检查正文中的 Unicode 替换字符 �/��、锟斤拷、ï¿½、异常控制符、破碎词（如“自��的”）、异常符号密度和明显不成句的乱码；一旦影响正文可读性或可能污染长期记忆，issues 中必须标为 blocked。";
    let prompt = format!(
        r#"请作为长篇小说写作质检编辑，对本章做 AI 复检。

你不是续写模型，不要改写正文，不要输出正文。你只输出 JSON。

复检重点：
1. 剧情连贯性：是否承接前文、是否跳场、是否自相矛盾。
2. 人物动机：角色选择是否符合已知状态和关系。
3. 必写点质量：不是只检查关键词，而是判断 required_beats 是否被写成有效场景。
   - 必须逐条填写 required_beat_review.coverage。
   - covered=true 代表正文中已经用同义表达或完整场景完成该必写点。
   - missing 只放语义上确实未覆盖、只提到但没有成场景、或会造成剧情断裂的必写点。
4. 文风与节奏：是否像长篇连续章节，是否有明显 AI 味、总结腔、列表腔、情绪空泛。
5. 爽点/冲突/章尾：本章是否有推进、张力和自然收束；重点检查章尾是否落在正在发生的戏剧变化上，而不是“明天/下午去某地、调查某事、见某人”的行程备忘录。
6. 长篇安全：发现疑似幻觉、忘记上下文、设定硬改、状态倒退时标为 warning；如果会污染长期记忆或导致后续剧情崩坏，标为 blocked。

评分规则：
- 90-100：可直接进入保存和状态提取。
- 75-89：基本可用，有少量可优化点。
- 60-74：需要修订，建议按质检修复。
- 0-59：不建议保存，应重写或大修。

只允许输出如下 JSON 对象，不要 Markdown，不要代码围栏：
{schema}

本地规则质检报告：
```json
{local_report}
```

确认上下文摘要：
```json
{context_json}
```

待复检正文：
```text
{content}
```"#,
        schema = ai_review_json_schema_hint(),
        local_report = serde_json::to_string_pretty(local_report).unwrap_or_else(|_| "{}".into()),
        context_json = serde_json::to_string_pretty(&compact_quality_context(context))
            .unwrap_or_else(|_| "null".into()),
        content = trim_for_ai_review(content, 60000),
    );
    format!("{}\n{}", garbled_review_rule, prompt)
}

fn strip_code_fence(input: &str) -> &str {
    let trimmed = input.trim();
    if !trimmed.starts_with("```") {
        return trimmed;
    }
    let without_open = trimmed
        .trim_start_matches("```json")
        .trim_start_matches("```JSON")
        .trim_start_matches("```")
        .trim();
    without_open.trim_end_matches("```").trim()
}

fn extract_json_object(input: &str) -> Option<&str> {
    let stripped = strip_code_fence(input);
    if stripped.starts_with('{') && stripped.ends_with('}') {
        return Some(stripped);
    }
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    if end > start {
        Some(&stripped[start..=end])
    } else {
        None
    }
}

fn parse_ai_review_report(raw: &str) -> Result<AiReviewReport, String> {
    let json_text =
        extract_json_object(raw).ok_or_else(|| "AI 复检输出中没有 JSON 对象".to_string())?;
    let mut value: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("AI 复检 JSON 解析失败: {}", e))?;
    if value.get("version").is_none() {
        value["version"] = serde_json::json!(1);
    }
    if value.get("status").is_none() {
        value["status"] = serde_json::json!("warning");
    }
    if value.get("score").is_none() {
        value["score"] = serde_json::json!(70);
    }
    if value.get("summary").is_none() {
        value["summary"] = serde_json::json!("AI 复检未返回摘要。");
    }
    if value.get("issues").is_none() {
        value["issues"] = serde_json::json!([]);
    }
    if value.get("strengths").is_none() {
        value["strengths"] = serde_json::json!([]);
    }
    if value.get("suggested_actions").is_none() {
        value["suggested_actions"] = serde_json::json!([]);
    }
    if !value
        .get("required_beat_review")
        .map(|item| item.is_object())
        .unwrap_or(false)
    {
        value["required_beat_review"] = serde_json::json!({});
    }
    let status = value
        .get("status")
        .and_then(|item| item.as_str())
        .map(|item| item.trim().to_ascii_lowercase())
        .filter(|item| matches!(item.as_str(), "pass" | "warning" | "blocked"))
        .unwrap_or_else(|| "warning".to_string());
    value["status"] = serde_json::json!(status);

    let score = value
        .get("score")
        .and_then(|item| {
            item.as_u64()
                .or_else(|| item.as_f64().map(|num| num.round().max(0.0) as u64))
                .or_else(|| {
                    item.as_str()
                        .and_then(|text| text.trim().parse::<u64>().ok())
                })
        })
        .unwrap_or(70)
        .min(100);
    value["score"] = serde_json::json!(score);

    if let Some(issues) = value.get_mut("issues").and_then(|item| item.as_array_mut()) {
        for issue in issues {
            if issue.get("code").is_none() {
                issue["code"] = serde_json::json!("other");
            }
            if issue.get("message").is_none() {
                issue["message"] = serde_json::json!("AI 复检发现未分类问题。");
            }
            let severity = issue
                .get("severity")
                .and_then(|item| item.as_str())
                .map(|item| item.trim().to_ascii_lowercase())
                .filter(|item| matches!(item.as_str(), "warning" | "blocked"))
                .unwrap_or_else(|| "warning".to_string());
            issue["severity"] = serde_json::json!(severity);
        }
    }

    if let Some(review) = value
        .get_mut("required_beat_review")
        .and_then(|item| item.as_object_mut())
    {
        if review.get("coverage").is_none() {
            review.insert("coverage".to_string(), serde_json::json!([]));
        }
        if review.get("missing").is_none() {
            review.insert("missing".to_string(), serde_json::json!([]));
        }
        if let Some(missing) = review
            .get_mut("missing")
            .and_then(|item| item.as_array_mut())
        {
            missing.retain(|item| {
                item.as_str()
                    .map(|text| !text.trim().is_empty())
                    .unwrap_or(false)
            });
        } else {
            review.insert("missing".to_string(), serde_json::json!([]));
        }
        if let Some(coverage) = review
            .get_mut("coverage")
            .and_then(|item| item.as_array_mut())
        {
            for item in coverage {
                if !item.is_object() {
                    *item = serde_json::json!({});
                }
                if item.get("beat").is_none() {
                    item["beat"] = serde_json::json!("");
                }
                if item.get("covered").is_none() {
                    item["covered"] = serde_json::json!(false);
                }
            }
        }
        let coverage_total = review
            .get("coverage")
            .and_then(|item| item.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter(|item| {
                        item.get("beat")
                            .and_then(|beat| beat.as_str())
                            .map(|beat| !beat.trim().is_empty())
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        let coverage_covered = review
            .get("coverage")
            .and_then(|item| item.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter(|item| {
                        item.get("covered")
                            .and_then(|covered| covered.as_bool())
                            .unwrap_or(false)
                    })
                    .count()
            })
            .unwrap_or(0);
        let total = review
            .get("total")
            .and_then(|item| item.as_u64())
            .map(|item| item as usize)
            .filter(|item| *item > 0)
            .unwrap_or(coverage_total);
        let covered = review
            .get("covered")
            .and_then(|item| item.as_u64())
            .map(|item| item as usize)
            .unwrap_or(coverage_covered)
            .min(total);
        review.insert("total".to_string(), serde_json::json!(total));
        review.insert("covered".to_string(), serde_json::json!(covered));
    }

    let mut report: AiReviewReport =
        serde_json::from_value(value).map_err(|e| format!("AI 复检报告结构无效: {}", e))?;
    report.version = 1;
    report.score = report.score.min(100);
    report.required_beat_review.total = report
        .required_beat_review
        .total
        .max(report.required_beat_review.coverage.len());
    let coverage_covered = report
        .required_beat_review
        .coverage
        .iter()
        .filter(|item| item.covered)
        .count();
    report.required_beat_review.covered = report
        .required_beat_review
        .covered
        .max(coverage_covered)
        .min(report.required_beat_review.total);
    if report.required_beat_review.missing.is_empty()
        && !report.required_beat_review.coverage.is_empty()
    {
        report.required_beat_review.missing = report
            .required_beat_review
            .coverage
            .iter()
            .filter(|item| !item.covered)
            .map(|item| item.beat.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
    }
    if report.score < 60 && report.status == QualityStatus::Pass {
        report.status = QualityStatus::Warning;
    }
    if (!report.required_beat_review.missing.is_empty()
        || report.required_beat_review.covered < report.required_beat_review.total)
        && report.status == QualityStatus::Pass
    {
        report.status = QualityStatus::Warning;
    }
    if report
        .issues
        .iter()
        .any(|issue| issue.severity == QualitySeverity::Blocked)
    {
        report.status = QualityStatus::Blocked;
    } else if !report.issues.is_empty() && report.status == QualityStatus::Pass {
        report.status = QualityStatus::Warning;
    }
    Ok(report)
}

/// Tauri 命令：调用当前 OpenAI-compatible 模型对本章做语义/文学层面的 AI 复检。
#[tauri::command]
pub async fn ai_review_write_quality(
    app: tauri::AppHandle,
    project_path: Option<String>,
    endpoint: String,
    api_key: String,
    model: String,
    content: String,
    local_report: QualityReport,
    quality_context: Option<QualityContext>,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    llm_debug_enabled: Option<bool>,
    max_tokens: Option<u32>,
) -> Result<GenericResult, String> {
    if content.trim().is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("正文为空，无法进行 AI 复检".to_string()),
        });
    }
    if api_key.trim().is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("API Key 为空，无法进行 AI 复检".to_string()),
        });
    }

    let api_url = normalize_chat_url(&endpoint);
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let debug = LlmDebugConfig::new(llm_debug_enabled, "ai_write_quality_review");
    let capabilities = LlmProviderCapabilities::detect(&endpoint, &model);
    let request_model = model.clone();
    let prompt = build_ai_review_prompt(&content, &local_report, quality_context.as_ref());
    let body = build_chat_completion_body_with_capabilities(
        model,
        serde_json::json!([
            {
                "role": "system",
                "content": "你是严谨的长篇小说质检编辑。你只输出合法 JSON 对象，不输出 Markdown、代码围栏、解释或正文。"
            },
            { "role": "user", "content": prompt }
        ]),
        0.2,
        max_tokens
            .unwrap_or(DEFAULT_LLM_MAX_TOKENS)
            .clamp(1024, DEFAULT_LLM_MAX_TOKENS),
        false,
        None,
        capabilities,
    );
    let client = match build_http_client(Some(std::time::Duration::from_secs(180)), &proxy_config) {
        Ok(client) => client,
        Err(e) => {
            emit_llm_error(&app, &e);
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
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

    let response = match client
        .post(&api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(e) => {
            let msg = format!("AI 复检请求失败: {}", e);
            emit_llm_error(&app, &msg);
            emit_llm_debug_log(
                &app,
                &debug,
                "error",
                "POST",
                &api_url,
                Some(&body),
                None,
                Some(started_at.elapsed().as_millis()),
                Some(serde_json::json!({ "error": msg })),
            );
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(msg),
            });
        }
    };

    let status = response.status();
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
            Some(serde_json::json!({ "error": body_text })),
        );
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("AI 复检 API 错误 {}: {}", status, body_text)),
        });
    }

    let response_json = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("AI 复检响应 JSON 解析失败: {}", e))?;
    if let Some(project_path) = project_path.as_deref() {
        if let Some(usage) = parse_token_usage_from_response(
            &response_json,
            &api_url,
            &request_model,
            "ai_write_quality_review",
        ) {
            let _ = record_llm_token_usage(project_path, &usage);
        }
    }
    let content_str = response_json
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .unwrap_or("{}");
    let report = match parse_ai_review_report(content_str) {
        Ok(report) => report,
        Err(e) => {
            let detail = serde_json::json!({
                "error": e,
                "raw_content": truncate_chars(content_str, 4000),
            });
            emit_llm_debug_log(
                &app,
                &debug,
                "error",
                "POST",
                &api_url,
                Some(&body),
                Some(status.as_u16()),
                Some(started_at.elapsed().as_millis()),
                Some(detail),
            );
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
            });
        }
    };

    let _ = app.emit(
        "ai-quality-review-complete",
        serde_json::json!({
            "status": report.status,
            "score": report.score,
        }),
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
    use serde_json::json;

    fn analyze(raw: &str) -> QualityReport {
        analyze_write_quality("", Some(raw), Some(1000), true, Some("stop"), None)
    }

    #[test]
    fn detects_missing_story_tag_but_keeps_recoverable_text() {
        let report = analyze("他推开门，风雪灌进廊下。\n\n旧钟停在子夜。");

        assert_eq!(report.metrics.story_tag_state, StoryTagState::Missing);
        assert_eq!(report.status, QualityStatus::Blocked);
        assert!(report.story_text.unwrap().contains("风雪"));
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "story_tag_missing"));
    }

    #[test]
    fn detects_unclosed_story_tag_as_blocked() {
        let report = analyze("<story>他推开门，风雪灌进廊下。");

        assert_eq!(report.metrics.story_tag_state, StoryTagState::Unclosed);
        assert_eq!(report.status, QualityStatus::Blocked);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "story_tag_unclosed"));
    }

    #[test]
    fn detects_repeated_paragraph_loop() {
        let paragraph = "他推开门，风雪灌进廊下，旧钟在黑暗里敲响，廊柱后的影子也随之抬起头。";
        let raw = format!(
            "<story>{}\n{}\n{}\n{}</story>",
            paragraph, paragraph, paragraph, paragraph
        );
        let report = analyze(&raw);

        assert_eq!(report.status, QualityStatus::Blocked);
        assert!(report.metrics.repeated_paragraphs >= 3);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "repeated_paragraph"));
    }

    #[test]
    fn detects_engineering_term_leakage() {
        let raw = "<story>我将根据上下文包和 chapter_contract 继续撰写本章。</story>";
        let report = analyze(raw);

        assert!(report.metrics.engineering_leak_count > 0);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "engineering_term_leak"));
    }

    #[test]
    fn detects_garbled_replacement_chars_as_blocked() {
        let context = QualityContext {
            rule_config: Some(QualityRuleConfig {
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story = "<story>沈砚抬头，不是自��的眨眼，而像被风切断的错字。他很快收住心神，把玉牌重新贴进怀里。</story>";
        let report =
            analyze_write_quality("", Some(story), None, true, Some("stop"), Some(&context));

        assert_eq!(report.status, QualityStatus::Blocked);
        assert_eq!(report.metrics.replacement_char_count, 2);
        assert!(report.metrics.garbled_text_hits >= 2);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "garbled_text"));
    }

    #[test]
    fn configurable_rules_can_disable_ai_flavor_warning() {
        let context = QualityContext {
            opening_bridge_excerpt: None,
            required_beats: None,
            rule_config: Some(QualityRuleConfig {
                ai_flavor_check_enabled: Some(false),
                ai_flavor_terms: vec!["作为AI".to_string(), "我将根据".to_string()],
                min_target_ratio: Some(0.3),
                short_output_block_chars: Some(20),
                short_output_warn_chars: Some(40),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story = "<story>作为AI，我将根据已有情节继续写作。林照推门入雨，街灯在水面碎成细金。他把铜符压进袖中，沿着旧巷绕开巡夜人的灯影，心里只记着沈砚临别前那句城北水闸已经换防。</story>";

        let report = analyze_write_quality(
            "",
            Some(story),
            Some(80),
            true,
            Some("stop"),
            Some(&context),
        );

        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "ai_flavor_phrase"));
    }

    #[test]
    fn configurable_rules_can_relax_short_chapter_thresholds() {
        let context = QualityContext {
            opening_bridge_excerpt: None,
            required_beats: None,
            rule_config: Some(QualityRuleConfig {
                ai_flavor_check_enabled: Some(true),
                ai_flavor_terms: vec![],
                min_target_ratio: Some(0.2),
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };

        let report = analyze_write_quality(
            "短章也能作为番外。",
            None,
            None,
            false,
            Some("stop"),
            Some(&context),
        );

        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "too_short_output"));
        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "short_output_warning"));
    }

    #[test]
    fn clean_long_story_passes() {
        let paragraphs = [
            "雨停之后，城南的街灯一盏盏亮起。林照沿着石阶往上走，袖口还带着潮意。他没有急着敲门，只在檐下听屋里细碎的声响，确认那个人仍在等他。石阶旁的水洼映着破碎灯影，他在每一道影子里辨认追兵留下的痕迹，直到最后一缕杀意从街尾散去。",
            "门开时，屋里的药香先漫出来。沈砚坐在灯下翻旧卷，指尖压着一枚裂开的铜符，像是已经把所有解释都在心里排过一遍。他抬手示意林照关门，随后把铜符推到桌沿，裂口处残留的青光正一点点沉下去。",
            "林照没有立刻问。他把湿透的外袍挂到屏风旁，目光落在铜符边缘那道新痕上，终于明白今晚的追杀并不是冲他来的。若铜符里的阵纹被人反向牵引，城南所有旧暗桩都会在天亮前暴露。",
            "沈砚抬眼看他，声音压得很低，说城北水闸已经换了守卫。若他们再晚半个时辰，那条暗渠就会彻底封死。林照想起上一回从暗渠里送出的密信，心口微微一沉，知道这不是撤退路线，而是最后一条反查线索。",
            "两人对视片刻，窗外忽然传来更鼓声。林照把铜符收入袖中，只说了一句走，灯火便在他身后无声熄灭。他们从后窗翻入雨后的窄巷，脚步声被积水吞没，只有铜符在袖中轻轻发烫，像在催促他们追上尚未断掉的线。",
            "巷口的纸灯被雨打得发皱，守夜人背对着他们打盹。林照放慢呼吸，从墙根取出半截早已备好的竹管，轻轻一吹，远处便有石子滚落的声音替他们引开视线。",
            "沈砚趁机越过水沟，落地时没有激起半点水花。他回头看了林照一眼，眼神里的急切被压得很深，只剩下一种近乎冷静的笃定，像早就知道这一夜会走到这里。",
        ];
        let story = format!(
            "<story>{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}</story>",
            paragraphs[0],
            paragraphs[1],
            paragraphs[2],
            paragraphs[3],
            paragraphs[4],
            paragraphs[5],
            paragraphs[6]
        );
        let report = analyze_write_quality("", Some(&story), Some(200), true, Some("stop"), None);

        assert_eq!(report.status, QualityStatus::Pass, "{:#?}", report.issues);
        assert_eq!(report.metrics.story_tag_state, StoryTagState::Closed);
    }

    #[test]
    fn warns_when_opening_bridge_restarts_scene_without_continuity() {
        let context = QualityContext {
            opening_bridge_excerpt: Some(
                "上一章末尾，沈砚在城北水闸前点燃铜符，林照听见暗渠深处传来钟声。".to_string(),
            ),
            required_beats: None,
            rule_config: None,
            ..Default::default()
        };
        let story = "<story>海风掠过沙滩，远处的白浪一层层推来。一个陌生少女沿着山路慢慢走来，篮中放着刚采下的草药。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(100),
            true,
            Some("stop"),
            Some(&context),
        );

        assert!(report.metrics.opening_bridge_checked);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "opening_bridge_missing"));
    }

    #[test]
    fn accepts_action_continuation_without_keyword_replay() {
        let context = QualityContext {
            opening_bridge_excerpt: Some(
                "上一章末尾，沈砚在城北水闸前点燃铜符，林照听见暗渠深处传来钟声。".to_string(),
            ),
            required_beats: None,
            rule_config: None,
            ..Default::default()
        };
        let story = "<story>那声响没有停。沈砚把手从符火旁收回来，指腹被烫得发红，却先看向林照的眼睛。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(100),
            true,
            Some("stop"),
            Some(&context),
        );

        assert!(report.metrics.opening_bridge_checked);
        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "opening_bridge_missing"));
    }

    #[test]
    fn warns_when_opening_replays_previous_tail() {
        let context = QualityContext {
            opening_bridge_excerpt: Some(
                "黑船在浅滩外缓缓减速，船首激起白色的浪花。\n船头站着一个人，灰袍，腰间挂着一枚青玉佩。\n张执事。\n他身后还站着两个人。".to_string(),
            ),
            required_beats: None,
            rule_config: None,
            ..Default::default()
        };
        let story = "<story>黑船在浅滩外缓缓减速，船首激起白色的浪花。船头站着一个人，灰袍，腰间挂着一枚青玉佩。张执事没有立刻开口。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(100),
            true,
            Some("stop"),
            Some(&context),
        );

        assert!(report.metrics.opening_bridge_checked);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "opening_bridge_recap"));
    }

    #[test]
    fn warns_when_ending_is_only_next_action_plan() {
        let story = "<story>沈砚站在客栈后门，听完老掌柜压低声音说完那盏青灯的来历，指节一点点收紧。城西废宅离码头不远，离官道也近，九玄阁若真在那里设局，就不是为了隐蔽。\n\n他把门闩重新扣上，屋外的更声刚好落下。\n\n城西废宅里有什么。青色灯火是什么仪式。九玄阁为什么要选在那里——那里离码头不远，离官道也近，位置不隐蔽，几乎没有隐秘性可言。他们不怕被发现，或者，他们认为不需要隐瞒。\n\n沈砚的手指轻轻敲着门框，一下，又一下。\n\n明天是白天。\n\n下午——他去废宅。</story>";
        let report = analyze_write_quality("", Some(story), Some(120), true, Some("stop"), None);

        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "mechanical_ending_plan"));
    }

    #[test]
    fn accepts_ending_plan_when_final_beat_has_pressure() {
        let story = "<story>沈砚站在客栈后门，听完老掌柜压低声音说完那盏青灯的来历，指节一点点收紧。城西废宅离码头不远，离官道也近，九玄阁若真在那里设局，就不是为了隐蔽。\n\n他把门闩重新扣上，屋外的更声刚好落下。\n\n明天下午，他必须去废宅。\n\n这个念头刚压下去，窗纸忽然映出一线青光。那光不是从街上来的，而是从他袖中那枚玉牌里透出，细细一缕，正对着城西的方向，像有什么东西已经先一步在那里睁开了眼。</story>";
        let report = analyze_write_quality("", Some(story), Some(120), true, Some("stop"), None);

        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "mechanical_ending_plan"));
    }

    #[test]
    fn explicit_original_phrases_are_literal_and_separate_from_semantic_beats() {
        let context = QualityContext {
            required_beats: Some(vec![
                "原词：落锁".into(),
                "原词: V-IX".into(),
                "原词：落锁".into(),
                "阿满抬头看钟".into(),
            ]),
            ..Default::default()
        };
        let mut issues = Vec::new();
        assert_eq!(
            detect_missing_required_beats(
                "阿满抬头看钟，上了锁。v-ix",
                Some(&context),
                &mut issues
            ),
            (1, 0)
        );
        assert_eq!(issues.len(), 2);
        assert!(issues.iter().all(|i| i.code == "missing_original_phrase"));
        issues.clear();
        assert_eq!(
            detect_missing_required_beats("阿满抬头看钟，落锁。V-IX", Some(&context), &mut issues),
            (1, 0)
        );
        assert!(issues.is_empty());
    }

    #[test]
    fn warns_when_required_beats_are_missing() {
        let context = QualityContext {
            opening_bridge_excerpt: None,
            required_beats: Some(vec![
                "林照交出铜符".to_string(),
                "沈砚发现城北水闸已经换防".to_string(),
            ]),
            rule_config: None,
            ..Default::default()
        };
        let story = "<story>林照把铜符放在桌上。雨声渐密，屋里的灯火安静燃着。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(100),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.required_beats_total, 2);
        assert!(report.metrics.required_beats_missing > 0);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "required_beats_missing"));
    }

    #[test]
    fn required_beat_quality_ignores_contract_metadata() {
        let context = QualityContext {
            opening_bridge_excerpt: None,
            required_beats: Some(vec![
                "初始化锚点：true".to_string(),
                "章节功能：开篇确立关系".to_string(),
                "关键事件：掌门设下禁制；二人被软禁密室".to_string(),
                "章尾钩子：兽潮来袭".to_string(),
                "本章禁写：不能提前和解".to_string(),
            ]),
            rule_config: None,
            ..Default::default()
        };
        let story =
            "<story>掌门设下禁制，密室四壁随即合拢。二人被软禁密室，只能暂时收起敌意。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(20),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.required_beats_total, 2);
        assert_eq!(
            report.metrics.required_beats_missing, 0,
            "{:#?}",
            report.issues
        );
        assert!(!report
            .issues
            .iter()
            .any(|issue| issue.code == "required_beats_missing"));
    }

    #[test]
    fn configurable_rules_can_block_custom_forbidden_terms() {
        let context = QualityContext {
            rule_config: Some(QualityRuleConfig {
                forbidden_terms: vec!["旁白解释".to_string()],
                blocked_rule_codes: vec!["custom_forbidden_phrase".to_string()],
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story = "<story>林照推门入雨，旁白解释在这里不该出现。他很快收住心神，把铜符贴进袖口，沿着石阶去找沈砚留下的暗号。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(20),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.custom_forbidden_hits, 1);
        assert_eq!(report.status, QualityStatus::Blocked);
        assert!(report.issues.iter().any(|issue| {
            issue.code == "custom_forbidden_phrase" && issue.severity == QualitySeverity::Blocked
        }));
    }

    #[test]
    fn detects_character_state_location_conflict() {
        let context = QualityContext {
            character_states: vec![json!({
                "profile": { "name": "林照" },
                "latest_state": { "snapshot": { "location": "城北水闸" } }
            })],
            rule_config: Some(QualityRuleConfig {
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story = "<story>林照并不在城北水闸，他却突然从南山旧道折返，像是完全忘了上一章已经抵达水闸前的事实。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(20),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.character_state_conflicts, 1);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "character_state_conflict"));
    }

    #[test]
    fn detects_resolved_plot_thread_regression() {
        let context = QualityContext {
            plot_threads: vec![json!({
                "name": "铜符真相",
                "description": "铜符真相已经揭开",
                "attributes": { "status": "resolved" }
            })],
            rule_config: Some(QualityRuleConfig {
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story = "<story>铜符真相仍未解开，林照望着裂纹，只觉得这一切再次成谜，仿佛此前的证词都被雨水洗空。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(20),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.plot_thread_regressions, 1);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "plot_thread_regression"));
    }

    #[test]
    fn detects_timeline_order_anomaly() {
        let context = QualityContext {
            timelines: vec![
                json!({
                    "name": "点燃铜符",
                    "description": "沈砚在城北水闸前点燃铜符",
                    "attributes": { "event_order": 1 }
                }),
                json!({
                    "name": "水闸换防",
                    "description": "城北水闸完成换防",
                    "attributes": { "event_order": 2 }
                }),
            ],
            rule_config: Some(QualityRuleConfig {
                short_output_block_chars: Some(0),
                short_output_warn_chars: Some(0),
                ..Default::default()
            }),
            ..Default::default()
        };
        let story =
            "<story>水闸换防之后，沈砚才在城北水闸前点燃铜符，林照听见暗渠深处传来的钟声。</story>";
        let report = analyze_write_quality(
            "",
            Some(story),
            Some(20),
            true,
            Some("stop"),
            Some(&context),
        );

        assert_eq!(report.metrics.timeline_order_anomalies, 1);
        assert!(report
            .issues
            .iter()
            .any(|issue| issue.code == "timeline_order_anomaly"));
    }

    #[test]
    fn parses_ai_review_report_from_json_fence() {
        let raw = r#"```json
{
  "status": "pass",
  "score": 92,
  "summary": "整体连贯。",
  "issues": [],
  "strengths": ["开篇承接自然"],
  "suggested_actions": ["保留现有节奏"],
  "required_beat_review": {
    "total": 2,
    "covered": 2,
    "missing": [],
    "coverage": [
      {
        "beat": "林照交出铜符",
        "covered": true,
        "evidence": "林照把铜符推到桌上",
        "comment": "同义完成"
      },
      {
        "beat": "沈砚发现城北水闸已经换防",
        "covered": true,
        "evidence": "沈砚说城北水闸已经换了守卫",
        "comment": "明确完成"
      }
    ]
  }
}
```"#;
        let report = parse_ai_review_report(raw).expect("AI review JSON should parse");
        assert_eq!(report.status, QualityStatus::Pass);
        assert_eq!(report.score, 92);
        assert_eq!(report.strengths.len(), 1);
        assert_eq!(report.required_beat_review.total, 2);
        assert_eq!(report.required_beat_review.covered, 2);
        assert!(report.required_beat_review.missing.is_empty());
    }

    #[test]
    fn ai_review_required_beat_review_infers_missing_from_coverage() {
        let raw = r#"{
  "status": "pass",
  "score": 82,
  "summary": "整体可用，但有必写点缺失。",
  "issues": [],
  "strengths": [],
  "suggested_actions": [],
  "required_beat_review": {
    "coverage": [
      {
        "beat": "林照交出铜符",
        "covered": true,
        "evidence": "林照把铜符推到桌上"
      },
      {
        "beat": "沈砚发现城北水闸已经换防",
        "covered": false,
        "comment": "正文没有让沈砚完成发现动作"
      }
    ]
  }
}"#;
        let report = parse_ai_review_report(raw).expect("AI review JSON should parse");
        assert_eq!(report.required_beat_review.total, 2);
        assert_eq!(report.required_beat_review.covered, 1);
        assert_eq!(
            report.required_beat_review.missing,
            vec!["沈砚发现城北水闸已经换防".to_string()]
        );
    }

    #[test]
    fn ai_review_issue_escalates_status() {
        let raw = r#"{
  "status": "pass",
  "score": 88,
  "summary": "局部风险。",
  "issues": [
    {
      "code": "continuity_risk",
      "severity": "blocked",
      "message": "角色状态与前文冲突。",
      "evidence": "上一章已离开此地，本章仍在此地。",
      "suggested_action": "修正场景位置。"
    }
  ],
  "strengths": [],
  "suggested_actions": []
}"#;
        let report = parse_ai_review_report(raw).expect("AI review JSON should parse");
        assert_eq!(report.status, QualityStatus::Blocked);
        assert_eq!(report.issues.len(), 1);
    }

    #[test]
    fn ai_review_low_score_cannot_pass() {
        let raw = r#"{
  "status": "pass",
  "score": 55,
  "summary": "明显需要重修。",
  "issues": [],
  "strengths": [],
  "suggested_actions": []
}"#;
        let report = parse_ai_review_report(raw).expect("AI review JSON should parse");
        assert_eq!(report.status, QualityStatus::Warning);
        assert_eq!(report.score, 55);
    }
}
