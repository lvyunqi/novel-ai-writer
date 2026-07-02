use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::common::GenericResult;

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
    pub rule_config: Option<QualityRuleConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QualityRuleConfig {
    pub ai_flavor_check_enabled: Option<bool>,
    #[serde(default)]
    pub ai_flavor_terms: Vec<String>,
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

    let opening: String = text.chars().take(350).collect();
    let normalized_opening = normalize_text(&opening);
    if normalized_opening.is_empty() {
        return true;
    }

    let tail: String = excerpt
        .chars()
        .rev()
        .take(260)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let keywords = unique_keywords(&tail, 2, 18);
    let matched_keywords = keywords
        .iter()
        .filter(|keyword| normalized_opening.contains(keyword.as_str()))
        .count();
    let chunk_matched = cjk_chunks(&tail, 6)
        .into_iter()
        .any(|chunk| normalized_opening.contains(&chunk));

    if matched_keywords == 0 && !chunk_matched {
        issues.push(make_issue(
            "opening_bridge_missing",
            QualitySeverity::Warning,
            "本章开头没有明显承接上一章尾部关键词，可能存在章节断裂。",
            Some(truncate_chars(excerpt, 160)),
            "人工确认开头是否自然承接；如确实断裂，请补写上一章余波、地点、动作或在场人物。",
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
    let opening_bridge_checked = detect_opening_bridge_gap(check_text, context, &mut issues);
    let (required_beats_total, required_beats_missing) =
        detect_missing_required_beats(check_text, context, &mut issues);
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

#[cfg(test)]
mod tests {
    use super::*;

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
            }),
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
            }),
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
    fn warns_when_opening_bridge_keywords_are_missing() {
        let context = QualityContext {
            opening_bridge_excerpt: Some(
                "上一章末尾，沈砚在城北水闸前点燃铜符，林照听见暗渠深处传来钟声。".to_string(),
            ),
            required_beats: None,
            rule_config: None,
        };
        let story = "<story>天亮时，南山的桃花开得正盛。少女沿着山路慢慢走来，篮中放着刚采下的草药。</story>";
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
    fn warns_when_required_beats_are_missing() {
        let context = QualityContext {
            opening_bridge_excerpt: None,
            required_beats: Some(vec![
                "林照交出铜符".to_string(),
                "沈砚发现城北水闸已经换防".to_string(),
            ]),
            rule_config: None,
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
}
