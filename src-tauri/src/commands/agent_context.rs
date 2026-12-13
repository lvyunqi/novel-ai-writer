use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;

use super::chapter::{list_chapters, read_chapter, ChapterEntry};
use super::character_state::get_latest_character_state;
use super::common::GenericResult;
use super::knowledge::{read_all_knowledge_entries, KnowledgeEntryData};
use super::outline::{OutlineData, OutlineNodeData};
use super::skill::{
    get_writing_style_guide_internal, query_writing_skill_internal,
    top_writing_skill_entries_internal, SkillKBEntry,
};
use super::summaries::{
    read_summary_store, refresh_summary_store_freshness, write_summary_store, TieredSummary,
};

/// 写作上下文包请求。字段来自前端章节定位，也可以由模型工具调用时显式传入。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChapterContextRequest {
    pub volume_title: Option<String>,
    #[serde(default)]
    pub volume_folder: Option<String>,
    pub chapter_title: Option<String>,
    #[serde(default)]
    pub chapter_id: Option<String>,
    #[serde(default)]
    pub chapter_filename: Option<String>,
    pub chapter_index: Option<usize>,
    pub involved_characters: Vec<String>,
    pub max_previous_chapters: usize,
    pub include_summaries: bool,
    pub long_context: bool,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub active_skill_ids: Vec<String>,
}

impl ChapterContextRequest {
    /// 从模型工具参数中解析上下文请求，并给可选项填入稳妥默认值。
    pub fn from_tool_args(args: &serde_json::Value) -> Self {
        let involved_characters = args
            .get("involved_characters")
            .and_then(|v| v.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        Self {
            volume_title: read_optional_string(args, "volume_title"),
            volume_folder: read_optional_string(args, "volume_folder"),
            chapter_title: read_optional_string(args, "chapter_title"),
            chapter_id: read_optional_string(args, "chapter_id"),
            chapter_filename: read_optional_string(args, "chapter_filename"),
            chapter_index: args
                .get("chapter_index")
                .and_then(|v| v.as_u64())
                .filter(|v| *v > 0)
                .map(|v| v as usize),
            involved_characters,
            max_previous_chapters: args
                .get("max_previous_chapters")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize)
                .unwrap_or(2)
                .clamp(1, 20),
            include_summaries: args
                .get("include_summaries")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            long_context: args
                .get("long_context")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
            max_output_tokens: args
                .get("max_output_tokens")
                .or_else(|| args.get("max_tokens"))
                .and_then(|v| v.as_u64())
                .filter(|v| *v > 0)
                .map(|v| v.min(u32::MAX as u64) as u32),
            active_skill_ids: Vec::new(),
        }
    }

    /// 用后端已知的当前章节信息补齐模型工具参数，避免模型漏填导致上下文包失效。
    pub fn merge_defaults(mut self, defaults: &ChapterContextRequest) -> Self {
        if self.volume_title.as_deref().unwrap_or("").trim().is_empty() {
            self.volume_title = defaults.volume_title.clone();
        }
        if self
            .volume_folder
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            self.volume_folder = defaults.volume_folder.clone();
        }
        if self
            .chapter_title
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            self.chapter_title = defaults.chapter_title.clone();
        }
        if self.chapter_id.as_deref().unwrap_or("").trim().is_empty() {
            self.chapter_id = defaults.chapter_id.clone();
        }
        if self
            .chapter_filename
            .as_deref()
            .unwrap_or("")
            .trim()
            .is_empty()
        {
            self.chapter_filename = defaults.chapter_filename.clone();
        }
        if self.chapter_index.is_none() {
            self.chapter_index = defaults.chapter_index;
        }
        if self.involved_characters.is_empty() {
            self.involved_characters = defaults.involved_characters.clone();
        }
        if self.max_previous_chapters == 0 {
            self.max_previous_chapters = defaults.max_previous_chapters.max(1);
        }
        self.long_context = self.long_context || defaults.long_context;
        if self.max_output_tokens.is_none() {
            self.max_output_tokens = defaults.max_output_tokens;
        }
        if self.active_skill_ids.is_empty() {
            self.active_skill_ids = defaults.active_skill_ids.clone();
        }
        self
    }

    /// 转成工具调用参数 JSON，供后端降级模式或强制工具阶段复用。
    pub fn to_tool_args(&self) -> serde_json::Value {
        json!({
            "volume_title": self.volume_title.clone().unwrap_or_default(),
            "volume_folder": self.volume_folder.clone().unwrap_or_default(),
            "chapter_title": self.chapter_title.clone().unwrap_or_default(),
            "chapter_id": self.chapter_id.clone().unwrap_or_default(),
            "chapter_filename": self.chapter_filename.clone().unwrap_or_default(),
            "chapter_index": self.chapter_index.unwrap_or(0),
            "involved_characters": self.involved_characters,
            "max_previous_chapters": self.max_previous_chapters.max(1),
            "include_summaries": self.include_summaries,
            "long_context": self.long_context,
            "max_output_tokens": self.max_output_tokens,
            "active_skill_ids": self.active_skill_ids,
        })
    }
}

fn read_optional_string(args: &serde_json::Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 与前端保存章节时一致的文件夹/文件名安全化规则。
pub fn sanitize_fs_name(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect()
}

fn truncate_middle(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }

    let head_len = max_chars / 3;
    let tail_len = max_chars.saturating_sub(head_len + 40);
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text
        .chars()
        .rev()
        .take(tail_len)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!("{}\n\n...(中间内容已截断)...\n\n{}", head, tail)
}

fn summary_status_rank(summary: &TieredSummary) -> i32 {
    match summary.status.as_str() {
        "fresh" => 0,
        "unknown" | "" => 1,
        _ => 9,
    }
}

fn summary_is_context_usable(summary: &TieredSummary) -> bool {
    matches!(summary.status.as_str(), "fresh" | "unknown" | "")
}

fn summary_distance_to_chapter(summary: &TieredSummary, chapter_index: Option<usize>) -> usize {
    let Some(chapter) = chapter_index else {
        return 0;
    };
    if chapter >= summary.start_chapter && chapter <= summary.end_chapter {
        return 0;
    }
    if summary.end_chapter < chapter {
        return chapter.saturating_sub(summary.end_chapter);
    }
    summary.start_chapter.saturating_sub(chapter) + 1000
}

fn summary_matches_context_volume(
    summary: &TieredSummary,
    volume_title: &str,
    volume_folder: &str,
) -> bool {
    volume_label_matches(volume_title, volume_folder, &summary.volume)
}

fn json_truncated_string_array(
    value: &serde_json::Value,
    key: &str,
    max_chars: usize,
) -> Vec<String> {
    value
        .get(key)
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| truncate_middle(item, max_chars))
                .collect()
        })
        .unwrap_or_default()
}

/// 将结构化弧摘要整理成写作模型更容易执行的连续性清单。
fn build_arc_continuity_from_summaries(summaries: &[serde_json::Value]) -> Vec<serde_json::Value> {
    summaries
        .iter()
        .filter_map(|summary| {
            let structured = summary.get("structured")?;
            if !structured.is_object() {
                return None;
            }
            let narrative_progress =
                json_truncated_string_array(structured, "narrative_progress", 360);
            let character_state_changes =
                json_truncated_string_array(structured, "character_state_changes", 360);
            let unresolved_hooks = json_truncated_string_array(structured, "unresolved_hooks", 320);
            let resolved_hooks = json_truncated_string_array(structured, "resolved_hooks", 260);
            let timeline_and_locations =
                json_truncated_string_array(structured, "timeline_and_locations", 260);
            let tonal_continuity = json_truncated_string_array(structured, "tonal_continuity", 260);
            let continuity_constraints =
                json_truncated_string_array(structured, "continuity_constraints", 360);
            let parent_merge_notes =
                json_truncated_string_array(structured, "parent_merge_notes", 360);
            let next_writing_focus =
                json_truncated_string_array(structured, "next_writing_focus", 320);

            if narrative_progress.is_empty()
                && character_state_changes.is_empty()
                && unresolved_hooks.is_empty()
                && resolved_hooks.is_empty()
                && timeline_and_locations.is_empty()
                && tonal_continuity.is_empty()
                && continuity_constraints.is_empty()
                && parent_merge_notes.is_empty()
                && next_writing_focus.is_empty()
            {
                return None;
            }

            Some(json!({
                "source_summary": {
                    "id": summary.get("id"),
                    "title": summary.get("title"),
                    "tier": summary.get("tier"),
                    "range": summary.get("range"),
                    "status": summary.get("status"),
                },
                "narrative_progress": narrative_progress,
                "character_state_changes": character_state_changes,
                "unresolved_hooks": unresolved_hooks,
                "resolved_hooks": resolved_hooks,
                "timeline_and_locations": timeline_and_locations,
                "tonal_continuity": tonal_continuity,
                "continuity_constraints": continuity_constraints,
                "parent_merge_notes": parent_merge_notes,
                "next_writing_focus": next_writing_focus,
            }))
        })
        .collect()
}

fn tail_excerpt(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    text.chars()
        .rev()
        .take(max_chars)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn head_excerpt(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn recent_text_blocks(text: &str, max_blocks: usize, max_chars_each: usize) -> Vec<String> {
    let mut blocks: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| head_excerpt(line, max_chars_each))
        .collect();
    if blocks.len() > max_blocks {
        blocks = blocks.split_off(blocks.len() - max_blocks);
    }
    blocks
}

fn load_outline_data(project_path: &str) -> Option<OutlineData> {
    let path = Path::new(project_path).join("outline.yaml");
    let content = std::fs::read_to_string(path).ok()?;
    serde_yaml::from_str::<OutlineData>(&content).ok()
}

fn string_array_from_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| {
            line.trim()
                .trim_start_matches(|c| c == '-' || c == '*' || c == '•')
                .trim()
                .to_string()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn split_labeled_line(line: &str) -> Option<(String, String)> {
    let (label, value) = line.split_once('：').or_else(|| line.split_once(':'))?;
    let label = label.trim().to_lowercase();
    let value = value.trim().to_string();
    if label.is_empty() || value.is_empty() {
        return None;
    }
    Some((label, value))
}

fn split_requirement_items(value: &str) -> Vec<String> {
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

fn is_contract_metadata_label(label: &str) -> bool {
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

/// 从大纲的附加要求中提取真正的剧情必写点，避免把章节功能/钩子/禁写等元数据误当剧情事件。
fn extract_custom_required_beats(lines: &[String]) -> Vec<String> {
    let mut beats = Vec::new();
    for line in lines {
        if let Some((label, value)) = split_labeled_line(line) {
            if is_required_beat_label(&label) {
                beats.extend(split_requirement_items(&value));
            } else if !is_contract_metadata_label(&label) {
                beats.push(line.trim().to_string());
            }
        } else {
            beats.push(line.trim().to_string());
        }
    }
    beats
        .into_iter()
        .filter(|beat| !beat.trim().is_empty())
        .collect()
}

fn get_json_string(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

fn read_project_bible(project_path: &str) -> Option<serde_json::Value> {
    let path = Path::new(project_path).join("config").join("theme.yaml");
    let content = std::fs::read_to_string(path).ok()?;
    serde_yaml::from_str::<serde_json::Value>(&content).ok()
}

fn json_string_vec(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn compact_project_bible(theme: Option<&serde_json::Value>) -> serde_json::Value {
    let Some(theme) = theme else {
        return json!({
            "available": false,
            "usage_instruction": "未读取到 config/theme.yaml；写作只能依赖大纲、前文和知识库。"
        });
    };

    let volume_roles = theme
        .get("volumes")
        .and_then(|item| item.as_array())
        .map(|volumes| {
            volumes
                .iter()
                .take(8)
                .map(|volume| {
                    json!({
                        "title": get_json_string(volume, "title"),
                        "role": truncate_middle(&get_json_string(volume, "role"), 260),
                        "summary": truncate_middle(&get_json_string(volume, "summary"), 320),
                        "ending_handoff": truncate_middle(&get_json_string(volume, "ending_handoff"), 260),
                        "forbidden_moves": json_string_vec(volume, "forbidden_moves"),
                    })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    json!({
        "available": true,
        "title": get_json_string(theme, "title"),
        "genre": get_json_string(theme, "genre"),
        "core_conflict": truncate_middle(&get_json_string(theme, "core_conflict"), 520),
        "plot_outline": truncate_middle(&get_json_string(theme, "plot_outline"), 900),
        "themes": json_string_vec(theme, "themes"),
        "ending_direction": truncate_middle(&get_json_string(theme, "ending_direction"), 520),
        "protagonist_arc": truncate_middle(&get_json_string(theme, "protagonist_arc"), 520),
        "forbidden_moves": json_string_vec(theme, "forbidden_moves"),
        "volume_roles": volume_roles,
        "usage_instruction": "这是初始化小说时确认的全书方向，写作时必须保持题材、核心冲突、主题表达、结局方向和主角弧线一致；它不替代当前章节契约，但用于防止剧情跑偏。"
    })
}

fn estimate_tokens_from_chars(chars: usize) -> usize {
    ((chars as f64) / 1.5).ceil() as usize
}

#[derive(Debug, Clone)]
struct ContextBudgetPlan {
    context_window_hint_tokens: usize,
    output_reserve_tokens: usize,
    safety_reserve_tokens: usize,
    input_budget_tokens: usize,
    previous_content_budget_chars: usize,
    summary_budget_chars: usize,
    summary_item_chars: usize,
    summary_limit: usize,
}

/// 根据长上下文开关和用户配置的输出 token 上限，给前文正文和摘要预留输入预算。
fn context_budget_plan(long_context: bool, max_output_tokens: Option<u32>) -> ContextBudgetPlan {
    let context_window_hint_tokens = if long_context { 1_000_000 } else { 128_000 };
    let requested_output = max_output_tokens.unwrap_or(32_000) as usize;
    let output_reserve_tokens = requested_output
        .max(1_024)
        .min(context_window_hint_tokens / 2);
    let safety_reserve_tokens = if long_context {
        (context_window_hint_tokens / 10).max(32_000)
    } else {
        (context_window_hint_tokens / 10).max(8_000)
    };
    let input_budget_tokens = context_window_hint_tokens
        .saturating_sub(output_reserve_tokens)
        .saturating_sub(safety_reserve_tokens)
        .max(8_000);
    let input_budget_chars = input_budget_tokens.saturating_mul(3) / 2;
    let previous_ratio_num = if long_context { 72 } else { 58 };
    let previous_content_budget_chars = input_budget_chars.saturating_mul(previous_ratio_num) / 100;
    let summary_budget_chars =
        input_budget_chars.saturating_mul(if long_context { 18 } else { 14 }) / 100;
    let summary_item_chars = if long_context { 12_000 } else { 4_000 };
    let summary_limit = if long_context { 80 } else { 16 };

    ContextBudgetPlan {
        context_window_hint_tokens,
        output_reserve_tokens,
        safety_reserve_tokens,
        input_budget_tokens,
        previous_content_budget_chars,
        summary_budget_chars,
        summary_item_chars,
        summary_limit,
    }
}

fn stable_hash_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

fn context_pack_metrics(context: &serde_json::Value) -> (usize, usize, String) {
    let serialized = serde_json::to_string(context).unwrap_or_default();
    let estimated_chars = serialized.chars().count();
    let estimated_tokens = estimate_tokens_from_chars(estimated_chars);
    let context_hash = stable_hash_hex(&serialized);
    (estimated_chars, estimated_tokens, context_hash)
}

fn normalize_match_text(value: &str) -> String {
    sanitize_fs_name(value)
        .trim_end_matches(".md")
        .trim()
        .to_lowercase()
}

fn volume_label_matches(volume_title: &str, volume_folder: &str, candidate: &str) -> bool {
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return false;
    }
    let volume_title = volume_title.trim();
    let volume_folder = volume_folder.trim();
    let normalized_candidate = normalize_match_text(candidate);
    let normalized_title = normalize_match_text(volume_title);
    let normalized_folder = normalize_match_text(volume_folder);

    candidate == volume_title
        || candidate == volume_folder
        || normalized_candidate == normalized_title
        || normalized_candidate == normalized_folder
        || (!volume_title.is_empty()
            && (candidate.contains(volume_title) || volume_title.contains(candidate)))
        || (!volume_folder.is_empty()
            && (candidate.contains(volume_folder) || volume_folder.contains(candidate)))
}

fn find_volume<'a>(
    outline: &'a OutlineData,
    volume_title: &str,
    volume_folder: &str,
) -> Option<&'a OutlineNodeData> {
    outline
        .volumes
        .iter()
        .find(|volume| volume_label_matches(volume_title, volume_folder, &volume.title))
}

fn find_outline_chapter<'a>(
    volume: &'a OutlineNodeData,
    chapter_title: &str,
    chapter_id: Option<&str>,
    chapter_filename: Option<&str>,
    chapter_index: Option<usize>,
) -> Option<(usize, &'a OutlineNodeData, &'static str)> {
    if let Some(id) = chapter_id.map(str::trim).filter(|id| !id.is_empty()) {
        if let Some((idx, chapter)) = volume
            .children
            .iter()
            .enumerate()
            .find(|(_, chapter)| chapter.id == id)
        {
            return Some((idx, chapter, "chapter_id"));
        }
    }

    if let Some(filename) = chapter_filename
        .map(normalize_match_text)
        .filter(|filename| !filename.is_empty())
    {
        if let Some((idx, chapter)) = volume.children.iter().enumerate().find(|(_, chapter)| {
            normalize_match_text(&format!("{}.md", chapter.title)) == filename
                || normalize_match_text(&chapter.title) == filename
                || normalize_match_text(&chapter.id) == filename
        }) {
            return Some((idx, chapter, "filename"));
        }
    }

    volume
        .children
        .iter()
        .enumerate()
        .find(|(_, chapter)| {
            chapter.title == chapter_title
                || (!chapter_title.is_empty()
                    && (chapter.title.contains(chapter_title)
                        || chapter_title.contains(&chapter.title)))
        })
        .map(|(idx, chapter)| (idx, chapter, "title"))
        .or_else(|| {
            chapter_index
                .and_then(|idx| idx.checked_sub(1))
                .and_then(|idx| {
                    volume
                        .children
                        .get(idx)
                        .map(|chapter| (idx, chapter, "index"))
                })
        })
}

fn build_chapter_contract(
    outline: Option<&OutlineData>,
    request: &ChapterContextRequest,
    volume_folder: &str,
    gaps: &mut Vec<serde_json::Value>,
) -> serde_json::Value {
    let volume_title = request.volume_title.as_deref().unwrap_or("");
    let chapter_title = request.chapter_title.as_deref().unwrap_or("");
    let mut required_beats = Vec::new();
    let mut scene_function = String::new();
    let mut emotional_target = "根据本章细纲自然推进人物情绪，不额外编造设定".to_string();
    let mut ending_hook = String::new();
    let mut outline_status = serde_json::Value::Null;

    if let Some(outline) = outline {
        if let Some(volume) = find_volume(outline, volume_title, volume_folder) {
            if let Some((idx, chapter, match_method)) = find_outline_chapter(
                volume,
                chapter_title,
                request.chapter_id.as_deref(),
                request.chapter_filename.as_deref(),
                request.chapter_index,
            ) {
                scene_function = if chapter.summary.trim().is_empty() {
                    format!("承接《{}》并推进本章剧情", volume.title)
                } else {
                    chapter.summary.clone()
                };
                required_beats.extend(chapter.key_events.iter().cloned());
                if required_beats.is_empty() && !chapter.summary.trim().is_empty() {
                    required_beats.push(chapter.summary.clone());
                }
                let custom_lines = string_array_from_lines(&chapter.custom_requirements);
                if !custom_lines.is_empty() {
                    required_beats.extend(extract_custom_required_beats(&custom_lines));
                    emotional_target = custom_lines.join("；");
                }
                if let Some(next) = volume.children.get(idx + 1) {
                    ending_hook = format!("自然推向下一章《{}》：{}", next.title, next.summary);
                }
                outline_status = json!({
                    "matched": true,
                    "volume_title": volume.title,
                    "chapter_title": chapter.title,
                    "chapter_id": chapter.id,
                    "match_method": match_method,
                    "chapter_position": idx + 1,
                    "total_chapters_in_volume": volume.children.len(),
                    "status": chapter.status,
                });
            } else {
                gaps.push(json!({
                    "kind": "outline_chapter_missing",
                    "severity": "warning",
                    "message": "大纲中没有精确匹配当前章节，已使用卷级信息和用户输入构建写作契约。",
                    "must_not_invent": true,
                }));
                scene_function = format!("根据当前卷《{}》的主线推进本章", volume.title);
                outline_status = json!({
                    "matched": false,
                    "volume_title": volume.title,
                    "reason": "chapter_not_found",
                    "nearby_chapters": nearby_outline_chapters(volume, request.chapter_index, 2),
                });
            }
        } else {
            gaps.push(json!({
                "kind": "outline_volume_missing",
                "severity": "warning",
                "message": "大纲中没有精确匹配当前卷，写作时只能参考全局大纲和已有正文。",
                "must_not_invent": true,
            }));
        }
    } else {
        gaps.push(json!({
            "kind": "outline_missing",
            "severity": "warning",
            "message": "未找到或无法解析 outline.yaml，无法生成完整章节契约。",
            "must_not_invent": true,
        }));
    }

    if required_beats.is_empty() {
        required_beats.push("围绕当前章节标题和前文状态推进剧情，不自行补设定。".to_string());
    }
    if scene_function.trim().is_empty() {
        scene_function = "承接前文，完成当前章节的剧情推进。".to_string();
    }
    if ending_hook.trim().is_empty() {
        ending_hook =
            "在合适的情节点自然收束，并保留下一章可承接的动作、问题或情绪余波。".to_string();
    }

    json!({
        "volume_title": request.volume_title,
        "chapter_title": request.chapter_title,
        "chapter_index": request.chapter_index,
        "target_words": if request.long_context { 4000 } else { 3000 },
        "scene_function": scene_function,
        "emotional_target": emotional_target,
        "required_beats": required_beats,
        "forbidden_moves": [
            "不得改写已确认角色状态、关系、伏笔和时间线。",
            "不得把缺失信息自行补成新设定。",
            "不得在正文中输出提纲、分析、工具调用记录或写作说明。"
        ],
        "ending_hook": ending_hook,
        "outline_status": outline_status,
    })
}

fn nearby_outline_chapters(
    volume: &OutlineNodeData,
    chapter_index: Option<usize>,
    radius: usize,
) -> Vec<serde_json::Value> {
    if volume.children.is_empty() {
        return Vec::new();
    }
    let center = chapter_index
        .and_then(|idx| idx.checked_sub(1))
        .filter(|idx| *idx < volume.children.len())
        .unwrap_or(0);
    let start = center.saturating_sub(radius);
    let end = (center + radius + 1).min(volume.children.len());
    volume.children[start..end]
        .iter()
        .enumerate()
        .map(|(offset, chapter)| {
            let idx = start + offset;
            json!({
                "chapter_id": chapter.id,
                "chapter_index": idx + 1,
                "title": chapter.title,
                "summary": chapter.summary,
                "status": chapter.status,
                "key_events": chapter.key_events,
                "characters_involved": chapter.characters_involved,
                "is_requested_index": chapter_index == Some(idx + 1),
            })
        })
        .collect()
}

fn build_opening_bridge(previous: &[serde_json::Value]) -> serde_json::Value {
    let Some(last) = previous.last() else {
        return json!({
            "available": false,
            "gap": "没有可读取的上一章正文，开头需要依据大纲和角色状态自然起笔。",
            "must_continue_from": "",
            "continuity_rule": "没有上一章正文时，不要伪造前情；用当前章节契约中的地点、人物和动作直接起笔。",
        });
    };

    let tail = get_json_string(last, "tail_excerpt");
    let bridge_excerpt = tail_excerpt(&tail, 900);
    let recent_tail_beats = recent_text_blocks(&tail, 5, 180);
    let last_moment = recent_tail_beats
        .last()
        .cloned()
        .unwrap_or_else(|| tail_excerpt(&bridge_excerpt, 180));
    let content_mode = get_json_string(last, "content_mode");
    let continuity_mode = if content_mode == "full_content" {
        "full_previous_chapter_available"
    } else {
        "tail_excerpt_only"
    };
    let must_not_repeat = recent_tail_beats
        .iter()
        .rev()
        .take(3)
        .cloned()
        .collect::<Vec<_>>();
    json!({
        "available": true,
        "source": {
            "volume": get_json_string(last, "volume"),
            "filename": get_json_string(last, "filename"),
            "title": get_json_string(last, "title"),
        },
        "continuity_mode": continuity_mode,
        "previous_tail_excerpt": bridge_excerpt,
        "recent_tail_beats": recent_tail_beats,
        "last_moment": last_moment,
        "must_not_repeat": must_not_repeat,
        "must_continue_from": "本章开头必须承接上一章末尾的动作结果、人物即时反应、未完成问题或新信息推进；承接不是复述上一章画面。",
        "continuity_rule": "把上一章当作同一段连续正文来读。若 previous_chapters 中最近章节 content_mode=full_content，必须基于完整前文续写，不要只围绕 previous_tail_excerpt 的词语做关键词复现。",
        "recommended_opening_moves": [
            "从上一章最后一句命令、动作、发现或威胁造成的直接结果写起。",
            "从在场人物对上一章最后信息的即时反应写起。",
            "从上一章未完成动作的下一拍写起，并在两三段内推进新信息。",
            "如需要环境，只写角色此刻注意到的新变化，不重新铺一遍已描述过的远景。"
        ],
        "forbidden_opening_moves": [
            "不要重复上一章尾段的环境、船只、人物站位、光芒、物件状态等已交代镜头。",
            "不要用“海风掠过”“夜色笼罩”“阳光照在”等通用环境句重新开场，除非它直接触发新动作或新发现。",
            "不要重新介绍上一章已经出现的人物身份、服饰、站位；只写新的动作、表情、距离或威胁变化。",
            "不要在章首输出章节号或章节标题。"
        ],
        "opening_success_criteria": [
            "读者感觉只是翻页继续读，而不是进入新一集。",
            "前三段至少出现一个新动作、新反应、新信息或新决策。",
            "允许复用少量关键实体名，但不能整句或整段复刻上一章尾段。"
        ],
    })
}

fn build_continuity_facts(
    characters: &[serde_json::Value],
    relationships: &[serde_json::Value],
    active_plot_threads: &[serde_json::Value],
    timelines: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let mut facts = Vec::new();

    for character in characters {
        let profile = character.get("profile").cloned().unwrap_or_default();
        if profile.get("warning").is_some() {
            continue;
        }
        if profile
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("confirmed")
            != "confirmed"
        {
            continue;
        }
        let latest_state = character.get("latest_state").cloned().unwrap_or_default();
        facts.push(json!({
            "kind": "character_state",
            "name": profile.get("name").and_then(|v| v.as_str()).unwrap_or("未知角色"),
            "fact": {
                "profile": profile,
                "latest_state": latest_state,
            },
            "source_ref": profile.get("first_appearance").and_then(|v| v.as_str()).unwrap_or("knowledge/characters.yaml"),
            "confidence": profile.get("confidence").and_then(|v| v.as_f64()).unwrap_or(1.0),
            "status": "confirmed",
            "conflict": false,
        }));
    }

    for relationship in relationships {
        facts.push(json!({
            "kind": "relationship",
            "name": relationship.get("name").and_then(|v| v.as_str()).unwrap_or("人物关系"),
            "fact": relationship,
            "source_ref": "knowledge/relationships.yaml",
            "confidence": relationship.get("confidence").and_then(|v| v.as_f64()).unwrap_or(1.0),
            "status": "confirmed",
            "conflict": false,
        }));
    }

    for thread in active_plot_threads {
        facts.push(json!({
            "kind": "plot_thread",
            "name": thread.get("name").and_then(|v| v.as_str()).unwrap_or("未命名伏笔"),
            "fact": thread,
            "source_ref": "knowledge/plot_threads.yaml",
            "confidence": thread.get("confidence").and_then(|v| v.as_f64()).unwrap_or(1.0),
            "status": "confirmed",
            "conflict": false,
        }));
    }

    for timeline in timelines {
        facts.push(json!({
            "kind": "timeline",
            "name": timeline.get("name").and_then(|v| v.as_str()).unwrap_or("时间线"),
            "fact": timeline,
            "source_ref": "knowledge/timelines.yaml",
            "confidence": timeline.get("confidence").and_then(|v| v.as_f64()).unwrap_or(1.0),
            "status": "confirmed",
            "conflict": false,
        }));
    }

    facts
}

fn relationship_mentions_entry(
    entry: &KnowledgeEntryData,
    character_names: &HashSet<String>,
) -> bool {
    if character_names.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {}",
        entry.name,
        entry.description,
        entry
            .attributes
            .get("source_character")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        entry
            .attributes
            .get("target_character")
            .and_then(|v| v.as_str())
            .unwrap_or(""),
        entry
            .attributes
            .get("participants")
            .map(|v| v.to_string())
            .unwrap_or_default()
    );
    character_names
        .iter()
        .any(|name| !name.is_empty() && haystack.contains(name))
}

fn build_relationship_context(
    all_entries: &[KnowledgeEntryData],
    character_names: &HashSet<String>,
    limit: usize,
) -> Vec<serde_json::Value> {
    all_entries
        .iter()
        .filter(|entry| entry.category == "relationship")
        .filter(|entry| entry.status == "confirmed")
        .filter(|entry| relationship_mentions_entry(entry, character_names))
        .take(limit)
        .map(|entry| {
            json!({
                "name": entry.name,
                "description": truncate_middle(&entry.description, 800),
                "attributes": entry.attributes,
                "source_refs": entry.source_refs,
                "confidence": entry.confidence,
                "status": entry.status,
            })
        })
        .collect()
}

/// 从已激活 skill 中抽取本章可执行风格指令；失败时降级为项目内置风格建议。
fn build_style_directives(
    app: Option<&tauri::AppHandle>,
    active_skill_ids: &[String],
    chapter_contract: &serde_json::Value,
) -> serde_json::Value {
    let mut executable_rules = vec![
        "句子、节奏和视角必须服务于本章契约。".to_string(),
        "优先保持项目既有风格；缺少 skill 时不要模仿未知作者。".to_string(),
        "正文中不得出现提纲、分析、工具调用记录或写作说明。".to_string(),
    ];
    let mut banned_phrases = vec![
        "作为AI".to_string(),
        "接下来我将".to_string(),
        "本章主要讲述".to_string(),
        "读者可以看到".to_string(),
    ];
    let mut pacing_suggestions =
        vec!["开头承接上一章动作和情绪，中段用动作/对话推进，结尾自然断章。".to_string()];
    let mut emotion_progression_methods =
        vec!["情绪变化必须通过角色选择、对话停顿和行动后果体现，不用作者总结替代。".to_string()];
    let mut source_skill_entries = Vec::new();
    let mut seen_skill_entries = HashSet::new();

    if let Some(app) = app {
        for skill_id in active_skill_ids.iter().filter(|id| !id.trim().is_empty()) {
            if let Ok(style_guide) = get_writing_style_guide_internal(app, skill_id) {
                if !style_guide.trim().is_empty() {
                    let applied_structured = apply_structured_style_guide(
                        &style_guide,
                        skill_id,
                        &mut executable_rules,
                        &mut banned_phrases,
                        &mut pacing_suggestions,
                        &mut emotion_progression_methods,
                        &mut source_skill_entries,
                    );
                    if !applied_structured {
                        executable_rules.push(format!(
                            "参考 skill={} 的整体风格基调：{}",
                            skill_id,
                            truncate_middle(&style_guide, 500)
                        ));
                        source_skill_entries.push(json!({
                            "skill_id": skill_id,
                            "source": "style_guide_legacy",
                        }));
                    }
                }
            }
        }

        // 固定召回核心风格维度，避免只靠模型临场 query 导致 Skill 风格漏注入。
        for (category, limit) in [
            ("narrative_voice", 2usize),
            ("pacing_rhythm", 2),
            ("dialogue_style", 2),
            ("scene_setting", 2),
            ("emotional_rendering", 2),
            ("transition_technique", 1),
            ("foreshadowing", 1),
        ] {
            if let Ok(entries) =
                top_writing_skill_entries_internal(app, active_skill_ids, Some(category), limit)
            {
                for entry in entries {
                    push_skill_entry_directive(
                        &entry,
                        "fixed_style_dimension",
                        &mut seen_skill_entries,
                        &mut executable_rules,
                        &mut banned_phrases,
                        &mut pacing_suggestions,
                        &mut emotion_progression_methods,
                        &mut source_skill_entries,
                    );
                }
            }
        }

        let scene_function = chapter_contract
            .get("scene_function")
            .and_then(|v| v.as_str())
            .unwrap_or("本章剧情推进");
        let emotional_target = chapter_contract
            .get("emotional_target")
            .and_then(|v| v.as_str())
            .unwrap_or("自然情绪推进");
        let query = format!(
            "scene_function: {}; emotional_target: {}; chapter execution instructions",
            scene_function, emotional_target
        );

        if let Ok(entries) = query_writing_skill_internal(app, active_skill_ids, &query, None) {
            for entry in entries.into_iter().take(5) {
                push_skill_entry_directive(
                    &entry,
                    "contract_query",
                    &mut seen_skill_entries,
                    &mut executable_rules,
                    &mut banned_phrases,
                    &mut pacing_suggestions,
                    &mut emotion_progression_methods,
                    &mut source_skill_entries,
                );
            }
        }
    }

    executable_rules.sort();
    executable_rules.dedup();
    banned_phrases.sort();
    banned_phrases.dedup();
    pacing_suggestions.sort();
    pacing_suggestions.dedup();
    emotion_progression_methods.sort();
    emotion_progression_methods.dedup();

    json!({
        "status": if active_skill_ids.is_empty() { "fallback_project_style" } else { "skill_integrated" },
        "executable_rules": executable_rules,
        "banned_phrases": banned_phrases,
        "pacing_suggestions": pacing_suggestions,
        "emotion_progression_methods": emotion_progression_methods,
        "source_skill_entries": source_skill_entries,
    })
}

fn skill_entry_instruction(entry: &SkillKBEntry) -> String {
    if entry.execution_instruction_template.trim().is_empty() {
        entry.description.clone()
    } else {
        entry.execution_instruction_template.clone()
    }
}

fn push_skill_entry_directive(
    entry: &SkillKBEntry,
    recall_source: &str,
    seen: &mut HashSet<String>,
    executable_rules: &mut Vec<String>,
    banned_phrases: &mut Vec<String>,
    pacing_suggestions: &mut Vec<String>,
    emotion_progression_methods: &mut Vec<String>,
    source_skill_entries: &mut Vec<serde_json::Value>,
) {
    let key = format!(
        "{}::{}::{}",
        entry.source_novel_id, entry.category, entry.id
    );
    if !seen.insert(key) {
        return;
    }

    let instruction = skill_entry_instruction(entry);
    if !instruction.trim().is_empty() {
        executable_rules.push(format!(
            "skill {} [{}]: {}",
            recall_source,
            entry.category,
            truncate_middle(&instruction, 300)
        ));
    }

    if !entry.applicable_scenes.is_empty() {
        pacing_suggestions.push(format!(
            "skill {} scenes {}: {}",
            recall_source,
            entry.applicable_scenes.join(", "),
            entry.name
        ));
    }

    let category = entry.category.as_str();
    let dimension = entry.dimension.as_str();
    if category.contains("emotion") || dimension.contains("emotion") {
        emotion_progression_methods.push(format!(
            "skill {} [{}]: {}",
            recall_source,
            entry.name,
            truncate_middle(&instruction, 260)
        ));
    }
    if category.contains("pacing")
        || category.contains("scene")
        || category.contains("transition")
        || category.contains("foreshadowing")
        || dimension.contains("pacing")
        || dimension.contains("scene")
        || dimension.contains("transition")
        || dimension.contains("foreshadowing")
    {
        pacing_suggestions.push(format!(
            "skill {} [{}]: {}",
            recall_source,
            entry.name,
            truncate_middle(&instruction, 260)
        ));
    }
    if category.contains("banned") || entry.name.contains("禁用") {
        banned_phrases.push(entry.name.clone());
    }

    source_skill_entries.push(json!({
        "skill_id": entry.source_novel_id,
        "entry_id": entry.id,
        "category": entry.category,
        "name": entry.name,
        "dimension": entry.dimension,
        "recall_source": recall_source,
        "quality_score": entry.quality_score,
        "source_chapters": entry.source_chapters,
    }));
}

fn json_string_array(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn push_directive_line(target: &mut Vec<String>, prefix: &str, text: &str, max_chars: usize) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    target.push(format!("{}{}", prefix, truncate_middle(text, max_chars)));
}

fn push_style_module_rules(
    modules: Option<&serde_json::Value>,
    prefix: &str,
    target: &mut Vec<String>,
    max_modules: usize,
    max_rules_per_module: usize,
    max_chars: usize,
) -> usize {
    let mut pushed = 0;
    let Some(modules) = modules.and_then(|value| value.as_array()) else {
        return pushed;
    };

    for module in modules.iter().take(max_modules) {
        let title = module
            .get("title")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim();
        let label = if title.is_empty() {
            format!("{}: ", prefix)
        } else {
            format!("{} {}: ", prefix, title)
        };

        let mut rules = json_string_array(module, "execution_rules");
        if rules.is_empty() {
            rules = json_string_array(module, "principles");
        }

        for rule in rules.into_iter().take(max_rules_per_module) {
            push_directive_line(target, &label, &rule, max_chars);
            pushed += 1;
        }
    }

    pushed
}

fn apply_structured_style_guide(
    style_guide: &str,
    skill_id: &str,
    executable_rules: &mut Vec<String>,
    banned_phrases: &mut Vec<String>,
    pacing_suggestions: &mut Vec<String>,
    emotion_progression_methods: &mut Vec<String>,
    source_skill_entries: &mut Vec<serde_json::Value>,
) -> bool {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(style_guide) else {
        return false;
    };

    let mut applied = 0usize;
    for item in json_string_array(&value, "style_portrait")
        .into_iter()
        .take(8)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} style portrait: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "pacing_model")
        .into_iter()
        .take(8)
    {
        push_directive_line(
            pacing_suggestions,
            &format!("skill={} pacing: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    applied += push_style_module_rules(
        value.get("emotion_modules"),
        &format!("skill={} emotion", skill_id),
        emotion_progression_methods,
        6,
        3,
        260,
    );
    applied += push_style_module_rules(
        value.get("character_methods"),
        &format!("skill={} character", skill_id),
        executable_rules,
        6,
        3,
        260,
    );
    applied += push_style_module_rules(
        value.get("dialogue_methods"),
        &format!("skill={} dialogue", skill_id),
        executable_rules,
        6,
        3,
        260,
    );
    for item in json_string_array(&value, "sentence_rhythm")
        .into_iter()
        .take(6)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} sentence rhythm: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "paragraph_texture")
        .into_iter()
        .take(6)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} paragraph texture: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "punctuation_habits")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} punctuation: ", skill_id),
            &item,
            220,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "diction_lexicon")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} diction: ", skill_id),
            &item,
            220,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "imagery_motifs")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} imagery: ", skill_id),
            &item,
            220,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "narrative_distance")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} narrative distance: ", skill_id),
            &item,
            220,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "dialogue_fingerprint")
        .into_iter()
        .take(6)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} dialogue fingerprint: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "scene_entry_exit")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            pacing_suggestions,
            &format!("skill={} scene entry/exit: ", skill_id),
            &item,
            240,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "transition_formulas")
        .into_iter()
        .take(5)
    {
        push_directive_line(
            pacing_suggestions,
            &format!("skill={} transition: ", skill_id),
            &item,
            240,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "prose_do_rules")
        .into_iter()
        .take(8)
    {
        push_directive_line(
            executable_rules,
            &format!("skill={} prose do: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "prose_avoid_rules")
        .into_iter()
        .take(8)
    {
        push_directive_line(banned_phrases, "", &item, 240);
        applied += 1;
    }
    for item in json_string_array(&value, "ending_hook_model")
        .into_iter()
        .take(6)
    {
        push_directive_line(
            pacing_suggestions,
            &format!("skill={} ending hook: ", skill_id),
            &item,
            260,
        );
        applied += 1;
    }
    for item in json_string_array(&value, "banned_writing_patterns")
        .into_iter()
        .take(12)
    {
        push_directive_line(banned_phrases, "", &item, 220);
        applied += 1;
    }
    if let Some(examples) = value
        .get("micro_examples")
        .and_then(|value| value.as_array())
    {
        for example in examples.iter().take(4) {
            let text = example
                .get("text")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .trim();
            if text.is_empty() {
                continue;
            }
            let technique = example
                .get("technique")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .trim();
            let transfer_rule = example
                .get("transfer_rule")
                .and_then(|value| value.as_str())
                .unwrap_or("")
                .trim();
            let source_chapter = example
                .get("source_chapter")
                .and_then(|value| value.as_u64())
                .unwrap_or(0);
            push_directive_line(
                executable_rules,
                &format!("skill={} micro example ch{}: ", skill_id, source_chapter),
                &format!(
                    "短范例「{}」；学习点：{}；迁移规则：{}；只迁移句法/节奏/意象/对白方法，不复制原文事实。",
                    text, technique, transfer_rule
                ),
                360,
            );
            applied += 1;
        }
    }

    if applied > 0 {
        source_skill_entries.push(json!({
            "skill_id": skill_id,
            "source": if value.get("schema_version").and_then(|v| v.as_u64()).unwrap_or(1) >= 3 { "style_guide_v3" } else { "style_guide_v2" },
            "schema_version": value.get("schema_version").cloned().unwrap_or(json!(1)),
        }));
    }

    applied > 0
}
fn is_conflicted_entry(entry: &KnowledgeEntryData) -> bool {
    entry.status == "conflicted"
        || entry
            .attributes
            .get("fact_status")
            .and_then(|value| value.as_str())
            == Some("conflicted")
        || entry
            .attributes
            .get("conflict")
            .and_then(|value| value.as_bool())
            .unwrap_or(false)
        || entry.attributes.contains_key("conflict_with")
        || entry.attributes.contains_key("conflict_reason")
}

fn build_knowledge_conflict_reports(
    entries: &[KnowledgeEntryData],
    limit: usize,
) -> Vec<serde_json::Value> {
    entries
        .iter()
        .filter(|entry| is_conflicted_entry(entry))
        .take(limit)
        .map(|entry| {
            json!({
                "kind": "knowledge_conflict",
                "severity": "blocked",
                "category": entry.category,
                "name": entry.name,
                "message": format!("知识库条目「{}」存在冲突，生成前应先人工确认或修正。", entry.name),
                "description": truncate_middle(&entry.description, 500),
                "source_refs": entry.source_refs,
                "confidence": entry.confidence,
                "status": entry.status,
                "conflict_with": entry.attributes.get("conflict_with").cloned().unwrap_or(serde_json::Value::Null),
                "conflict_reason": entry.attributes.get("conflict_reason").cloned().unwrap_or(serde_json::Value::Null),
                "must_not_invent": true,
            })
        })
        .collect()
}

fn compact_outline_focus(
    outline: &OutlineData,
    volume_title: Option<&str>,
    volume_folder: Option<&str>,
    chapter_title: Option<&str>,
    chapter_id: Option<&str>,
    chapter_filename: Option<&str>,
    chapter_index: Option<usize>,
) -> serde_json::Value {
    let title = volume_title.unwrap_or("");
    let folder = volume_folder.unwrap_or("");
    let matched_volume = find_volume(outline, title, folder);

    if let Some(volume) = matched_volume {
        let matched_chapter = find_outline_chapter(
            volume,
            chapter_title.unwrap_or(""),
            chapter_id,
            chapter_filename,
            chapter_index,
        );
        let current_idx = matched_chapter.map(|(idx, _, _)| idx);
        let nearby = current_idx
            .map(|idx| {
                let start = idx.saturating_sub(2);
                let end = (idx + 3).min(volume.children.len());
                volume.children[start..end]
                    .iter()
                    .map(|chapter| {
                        let chapter_position = start
                            + volume.children[start..end]
                                .iter()
                                .position(|item| item.id == chapter.id)
                                .unwrap_or(0)
                            + 1;
                        json!({
                            "chapter_id": chapter.id,
                            "chapter_index": chapter_position,
                            "title": chapter.title,
                            "summary": chapter.summary,
                            "status": chapter.status,
                            "key_events": chapter.key_events,
                            "characters_involved": chapter.characters_involved,
                            "is_current": current_idx == Some(chapter_position - 1),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| nearby_outline_chapters(volume, chapter_index, 3));

        json!({
            "book_title": outline.title,
            "volume": {
                "title": volume.title,
                "summary": volume.summary,
                "key_events": volume.key_events,
            },
            "nearby_chapters": nearby,
            "selection": {
                "matched": matched_chapter.is_some(),
                "match_method": matched_chapter.map(|(_, _, method)| method),
                "gap": if matched_chapter.is_none() { json!("大纲未精确定位当前章节，已提供邻近章节片段供保守参考。") } else { serde_json::Value::Null },
                "must_not_invent": matched_chapter.is_none(),
            },
        })
    } else {
        json!({
            "book_title": outline.title,
            "volumes": outline.volumes.iter().map(|volume| {
                json!({
                    "title": volume.title,
                    "summary": volume.summary,
                    "chapters": volume.children.iter().take(6).map(|chapter| {
                        json!({
                            "title": chapter.title,
                            "summary": chapter.summary,
                            "status": chapter.status,
                        })
                    }).collect::<Vec<_>>()
                })
            }).collect::<Vec<_>>(),
        })
    }
}

fn select_previous_chapters(
    total: usize,
    current_pos: usize,
    max_previous: usize,
    long_context: bool,
) -> Vec<(usize, &'static str)> {
    if total == 0 || current_pos == 0 {
        return Vec::new();
    }
    let capped_current = current_pos.min(total);
    let mut selected: Vec<(usize, &'static str)> = Vec::new();

    if !long_context {
        let start = capped_current.saturating_sub(max_previous);
        return (start..capped_current).map(|idx| (idx, "recent")).collect();
    }

    if max_previous <= 1 {
        return vec![(capped_current.saturating_sub(1), "recent")];
    }

    selected.push((0, "foundation"));
    let remaining_slots = max_previous.saturating_sub(1);
    let recent_count = if remaining_slots <= 12 {
        remaining_slots.min(8)
    } else {
        (remaining_slots.saturating_mul(2) / 3)
            .clamp(8, 48)
            .min(remaining_slots)
    };
    let recent_start = capped_current.saturating_sub(recent_count);
    let checkpoint_budget = remaining_slots.saturating_sub(recent_count);
    if checkpoint_budget > 0 && recent_start > 1 {
        for step in 1..=checkpoint_budget {
            let idx = (recent_start * step) / (checkpoint_budget + 1);
            if idx > 0 && idx < recent_start {
                selected.push((idx, "checkpoint"));
            }
        }
    }
    for idx in recent_start..capped_current {
        selected.push((idx, "recent"));
    }
    selected.sort_by_key(|(idx, _)| *idx);
    selected.dedup_by_key(|(idx, _)| *idx);
    selected
}

fn previous_chapter_budget_priority(reason: &str) -> u8 {
    match reason {
        // 最近章节直接决定承接，预算不足时必须优先保住。
        "recent" => 0,
        // 开篇/基石章节常含世界观和文风锚点，优先级仅次于最近章节。
        "foundation" => 1,
        _ => 2,
    }
}

fn chapter_matches_context_request(
    chapter: &ChapterEntry,
    request: &ChapterContextRequest,
    volume_title: &str,
    volume_folder: &str,
    chapter_title: &str,
) -> bool {
    let requested_filename = request.chapter_filename.as_deref().unwrap_or("");
    let requested_id = request.chapter_id.as_deref().unwrap_or("");
    let volume_matches = volume_label_matches(volume_title, volume_folder, &chapter.volume);
    let requested_id_matches_current_volume = !requested_id.is_empty()
        && volume_matches
        && (normalize_match_text(&chapter.filename) == normalize_match_text(requested_id)
            || normalize_match_text(&chapter.title) == normalize_match_text(requested_id));

    requested_id_matches_current_volume
        || (volume_matches
            && !requested_filename.is_empty()
            && normalize_match_text(&chapter.filename) == normalize_match_text(requested_filename))
        || (volume_matches
            && (chapter.title == chapter_title
                || chapter.filename.trim_end_matches(".md") == chapter_title
                || (!chapter_title.is_empty() && chapter_title.contains(&chapter.title))))
}

/// 在全书章节序列中定位当前章的插入位置，确保卷首也能承接上一卷末尾。
fn infer_current_chapter_global_position(
    chapters: &[ChapterEntry],
    request: &ChapterContextRequest,
    outline: Option<&OutlineData>,
    volume_title: &str,
    volume_folder: &str,
    chapter_title: &str,
) -> usize {
    if let Some(pos) = chapters.iter().position(|chapter| {
        chapter_matches_context_request(
            chapter,
            request,
            volume_title,
            volume_folder,
            chapter_title,
        )
    }) {
        return pos;
    }

    let same_volume_indices = chapters
        .iter()
        .enumerate()
        .filter_map(|(idx, chapter)| {
            volume_label_matches(volume_title, volume_folder, &chapter.volume).then_some(idx)
        })
        .collect::<Vec<_>>();

    if let Some(local_index) = request.chapter_index.and_then(|idx| idx.checked_sub(1)) {
        if let Some(global_index) = same_volume_indices.get(local_index) {
            return *global_index;
        }
        if let Some(last_same_volume) = same_volume_indices.last() {
            return last_same_volume + 1;
        }
        if let Some(insert_position) =
            infer_outline_volume_insert_position(chapters, outline, volume_title, volume_folder)
        {
            return insert_position;
        }
    }

    same_volume_indices
        .last()
        .map(|idx| idx + 1)
        .or_else(|| {
            infer_outline_volume_insert_position(chapters, outline, volume_title, volume_folder)
        })
        .unwrap_or(chapters.len())
        .min(chapters.len())
}

fn outline_volume_index(
    outline: &OutlineData,
    volume_title: &str,
    volume_folder: &str,
) -> Option<usize> {
    outline
        .volumes
        .iter()
        .position(|volume| volume_label_matches(volume_title, volume_folder, &volume.title))
}

fn outline_chapter_index(volume: &OutlineNodeData, chapter: &ChapterEntry) -> Option<usize> {
    let filename = normalize_match_text(&chapter.filename);
    let title = normalize_match_text(&chapter.title);
    volume.children.iter().position(|node| {
        normalize_match_text(&node.title) == title
            || normalize_match_text(&format!("{}.md", node.title)) == filename
            || normalize_match_text(&node.id) == filename
    })
}

fn outline_context_order(outline: &OutlineData, chapter: &ChapterEntry) -> Option<(usize, usize)> {
    let volume_index = outline.volumes.iter().position(|volume| {
        volume_label_matches(
            &volume.title,
            &sanitize_fs_name(&volume.title),
            &chapter.volume,
        )
    })?;
    let chapter_index =
        outline_chapter_index(&outline.volumes[volume_index], chapter).unwrap_or(usize::MAX);
    Some((volume_index, chapter_index))
}

/// 写作上下文必须按大纲中的全书顺序读取章节；找不到大纲映射时才保留文件系统兜底顺序。
fn order_chapters_for_context(
    chapters: Vec<ChapterEntry>,
    outline: Option<&OutlineData>,
) -> Vec<ChapterEntry> {
    let Some(outline) = outline else {
        return chapters;
    };
    let mut indexed = chapters.into_iter().enumerate().collect::<Vec<_>>();
    indexed.sort_by(|(left_idx, left), (right_idx, right)| {
        let left_order = outline_context_order(outline, left).unwrap_or((usize::MAX, usize::MAX));
        let right_order = outline_context_order(outline, right).unwrap_or((usize::MAX, usize::MAX));
        left_order
            .cmp(&right_order)
            .then_with(|| left.volume.cmp(&right.volume))
            .then_with(|| left.filename.cmp(&right.filename))
            .then_with(|| left_idx.cmp(right_idx))
    });
    indexed
        .into_iter()
        .map(|(_, chapter)| chapter)
        .collect::<Vec<_>>()
}

fn infer_outline_volume_insert_position(
    chapters: &[ChapterEntry],
    outline: Option<&OutlineData>,
    volume_title: &str,
    volume_folder: &str,
) -> Option<usize> {
    let outline = outline?;
    let current_volume_index = outline_volume_index(outline, volume_title, volume_folder)?;
    chapters
        .iter()
        .enumerate()
        .find_map(|(idx, chapter)| {
            let chapter_volume_index = outline.volumes.iter().position(|volume| {
                volume_label_matches(
                    &volume.title,
                    &sanitize_fs_name(&volume.title),
                    &chapter.volume,
                )
            })?;
            (chapter_volume_index > current_volume_index).then_some(idx)
        })
        .or(Some(chapters.len()))
}

fn volume_chapter_index(chapters: &[ChapterEntry], global_index: usize) -> usize {
    let Some(chapter) = chapters.get(global_index) else {
        return global_index + 1;
    };
    chapters
        .iter()
        .take(global_index + 1)
        .filter(|item| item.volume == chapter.volume)
        .count()
}

/// 构建旧版上下文包，供 v2 包装层复用并保持旧字段兼容。
async fn build_legacy_chapter_context_pack(
    project_path: &str,
    request: ChapterContextRequest,
) -> String {
    let volume_title = request.volume_title.as_deref().unwrap_or("");
    let volume_folder = request
        .volume_folder
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| sanitize_fs_name(volume_title));
    let chapter_title = request.chapter_title.as_deref().unwrap_or("");
    let budget_plan = context_budget_plan(request.long_context, request.max_output_tokens);
    let max_previous = if request.long_context {
        request.max_previous_chapters.clamp(1, 80)
    } else {
        request.max_previous_chapters.clamp(1, 4)
    };
    let previous_fallback_tail_chars = if request.long_context { 40000 } else { 8000 };
    let summary_chars = budget_plan.summary_item_chars;
    let character_desc_chars = if request.long_context { 3000 } else { 1200 };
    let plot_thread_chars = if request.long_context { 3000 } else { 1200 };
    let summary_limit = budget_plan.summary_limit;
    let character_limit = if request.long_context { 30 } else { 12 };
    let relationship_limit = if request.long_context { 30 } else { 10 };
    let plot_thread_limit = if request.long_context { 40 } else { 12 };
    let timeline_limit = if request.long_context { 10 } else { 3 };

    let outline_data = load_outline_data(project_path);
    let outline_focus = outline_data
        .as_ref()
        .map(|outline| {
            compact_outline_focus(
                outline,
                request.volume_title.as_deref(),
                Some(&volume_folder),
                request.chapter_title.as_deref(),
                request.chapter_id.as_deref(),
                request.chapter_filename.as_deref(),
                request.chapter_index,
            )
        })
        .unwrap_or_else(|| json!({"warning": "未找到或无法解析 outline.yaml"}));

    let chapters = list_chapters(project_path.to_string())
        .await
        .unwrap_or_default();
    let chapters = order_chapters_for_context(chapters, outline_data.as_ref());
    let current_pos = infer_current_chapter_global_position(
        &chapters,
        &request,
        outline_data.as_ref(),
        volume_title,
        &volume_folder,
        chapter_title,
    );

    let previous_selection = select_previous_chapters(
        chapters.len(),
        current_pos,
        max_previous,
        request.long_context,
    );

    let mut selected_previous = Vec::new();
    for (idx, reason) in previous_selection {
        let Some(chapter) = chapters.get(idx) else {
            continue;
        };
        let volume_chapter_index = volume_chapter_index(&chapters, idx);
        let content = read_chapter(
            project_path.to_string(),
            chapter.volume.clone(),
            chapter.filename.clone(),
        )
        .await
        .ok()
        .and_then(|res| res.data)
        .unwrap_or_default();

        selected_previous.push((idx, reason, chapter, volume_chapter_index, content));
    }

    let mut allocation_order = (0..selected_previous.len()).collect::<Vec<_>>();
    allocation_order.sort_by(|left, right| {
        let left_item = &selected_previous[*left];
        let right_item = &selected_previous[*right];
        previous_chapter_budget_priority(left_item.1)
            .cmp(&previous_chapter_budget_priority(right_item.1))
            .then_with(|| right_item.0.cmp(&left_item.0))
    });

    let mut remaining_previous_chars = budget_plan.previous_content_budget_chars;
    let mut allocations: Vec<(String, &'static str, usize, usize)> = selected_previous
        .iter()
        .map(|item| {
            (
                String::new(),
                "omitted_budget_exhausted",
                0,
                item.4.chars().count(),
            )
        })
        .collect();

    for position in allocation_order {
        let content = &selected_previous[position].4;
        let source_chars = content.chars().count();
        if source_chars == 0 {
            allocations[position] = (String::new(), "empty", 0, 0);
            continue;
        }
        if source_chars <= remaining_previous_chars {
            allocations[position] = (content.clone(), "full_content", source_chars, source_chars);
            remaining_previous_chars = remaining_previous_chars.saturating_sub(source_chars);
            continue;
        }
        if remaining_previous_chars > 0 {
            let excerpt_chars = remaining_previous_chars
                .min(source_chars)
                .min(previous_fallback_tail_chars);
            let excerpt = tail_excerpt(content, excerpt_chars);
            let included_chars = excerpt.chars().count();
            allocations[position] = (excerpt, "tail_excerpt", included_chars, source_chars);
            remaining_previous_chars = remaining_previous_chars.saturating_sub(included_chars);
        }
    }

    let mut previous = Vec::new();
    for ((idx, reason, chapter, volume_chapter_index, _content), allocation) in
        selected_previous.into_iter().zip(allocations.into_iter())
    {
        let (included_content, content_mode, included_chars, source_chars) = allocation;
        previous.push(json!({
            "chapter_index": volume_chapter_index,
            "global_chapter_index": idx + 1,
            "selection_reason": reason,
            "selection_scope": "full_book",
            "relative_to_current_volume": if volume_label_matches(volume_title, &volume_folder, &chapter.volume) { "same_volume" } else { "cross_volume" },
            "volume": chapter.volume,
            "filename": chapter.filename,
            "title": chapter.title,
            "content_mode": content_mode,
            "content_chars": source_chars,
            "included_chars": included_chars,
            "omitted_chars": source_chars.saturating_sub(included_chars),
            "content_field": "tail_excerpt",
            "tail_excerpt": included_content,
        }));
    }

    let summaries = if request.include_summaries {
        let mut store = read_summary_store(project_path);
        if refresh_summary_store_freshness(project_path, &mut store) {
            let _ = write_summary_store(project_path, &store);
        }
        let mut matched = store
            .summaries
            .into_iter()
            .filter(|summary| {
                summary_is_context_usable(summary)
                    && (request.long_context
                        || summary_matches_context_volume(summary, volume_title, &volume_folder))
            })
            .collect::<Vec<_>>();
        matched.sort_by(|a, b| {
            let a_same_volume = summary_matches_context_volume(a, volume_title, &volume_folder);
            let b_same_volume = summary_matches_context_volume(b, volume_title, &volume_folder);
            (!a_same_volume)
                .cmp(&(!b_same_volume))
                .then(summary_status_rank(a).cmp(&summary_status_rank(b)))
                .then(b.tier.cmp(&a.tier))
                .then(
                    summary_distance_to_chapter(a, request.chapter_index)
                        .cmp(&summary_distance_to_chapter(b, request.chapter_index)),
                )
                .then(b.updated_at.cmp(&a.updated_at))
                .then(b.created_at.cmp(&a.created_at))
        });

        let mut selected_summaries = Vec::new();
        let mut used_summary_chars = 0usize;
        for summary in matched.into_iter().take(summary_limit) {
            let source_content_chars = summary.content.chars().count();
            let content = truncate_middle(&summary.content, summary_chars);
            let included_content_chars = content.chars().count();
            let item = json!({
                    "id": summary.id,
                    "tier": summary.tier,
                    "title": summary.title,
                    "status": summary.status,
                    "stale_reason": summary.stale_reason,
                    "range": [summary.start_chapter, summary.end_chapter],
                    "source_refs": summary.source_refs,
                    "structured": summary.structured,
                    "content_chars": source_content_chars,
                    "included_chars": included_content_chars,
                    "omitted_chars": source_content_chars.saturating_sub(included_content_chars),
                    "content": content,
            });
            let item_chars = serde_json::to_string(&item)
                .map(|raw| raw.chars().count())
                .unwrap_or(included_content_chars);
            if !selected_summaries.is_empty()
                && used_summary_chars.saturating_add(item_chars) > budget_plan.summary_budget_chars
            {
                break;
            }
            used_summary_chars = used_summary_chars.saturating_add(item_chars);
            selected_summaries.push(item);
        }
        selected_summaries
    } else {
        Vec::new()
    };

    let mut character_names: HashSet<String> = request
        .involved_characters
        .iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();

    if let Some(outline) = load_outline_data(project_path) {
        for volume in outline.volumes {
            for chapter in volume.children {
                if chapter.title == chapter_title || chapter_title.contains(&chapter.title) {
                    for name in chapter.characters_involved {
                        if !name.trim().is_empty() {
                            character_names.insert(name);
                        }
                    }
                }
            }
        }
    }

    let all_entries = read_all_knowledge_entries(project_path);
    let knowledge_conflicts = build_knowledge_conflict_reports(&all_entries, 20);
    let mut characters = Vec::new();
    for name in character_names.iter().take(character_limit) {
        let profile = all_entries
            .iter()
            .find(|entry| entry.category == "character" && entry.name == *name)
            .filter(|entry| entry.status == "confirmed")
            .map(|entry| {
                json!({
                    "name": entry.name,
                    "description": truncate_middle(&entry.description, character_desc_chars),
                    "attributes": entry.attributes,
                    "first_appearance": entry.first_appearance,
                    "source_refs": entry.source_refs,
                    "confidence": entry.confidence,
                    "status": entry.status,
                })
            })
            .unwrap_or_else(|| json!({"name": name, "warning": "知识库中未找到精确角色档案"}));

        let latest_state = get_latest_character_state(project_path.to_string(), name.clone())
            .await
            .ok()
            .flatten();

        characters.push(json!({
            "profile": profile,
            "latest_state": latest_state,
        }));
    }

    let relationships =
        build_relationship_context(&all_entries, &character_names, relationship_limit);

    let active_plot_threads = all_entries
        .iter()
        .filter(|entry| entry.category == "plot_thread")
        .filter(|entry| entry.status == "confirmed")
        .filter(|entry| {
            entry
                .attributes
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("active")
                != "abandoned"
        })
        .take(plot_thread_limit)
        .map(|entry| {
            json!({
                "name": entry.name,
                "description": truncate_middle(&entry.description, plot_thread_chars),
                "attributes": entry.attributes,
                "source_refs": entry.source_refs,
                "confidence": entry.confidence,
                "status": entry.status,
            })
        })
        .collect::<Vec<_>>();

    let timelines = all_entries
        .iter()
        .filter(|entry| entry.category == "timeline")
        .filter(|entry| entry.status == "confirmed")
        .take(timeline_limit)
        .map(|entry| {
            json!({
                "name": entry.name,
                "description": truncate_middle(&entry.description, 800),
                "attributes": entry.attributes,
                "source_refs": entry.source_refs,
                "confidence": entry.confidence,
                "status": entry.status,
            })
        })
        .collect::<Vec<_>>();

    let previous_source_chars = previous
        .iter()
        .filter_map(|item| item.get("content_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();
    let previous_included_chars = previous
        .iter()
        .filter_map(|item| item.get("included_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();
    let summary_included_chars = summaries
        .iter()
        .filter_map(|item| item.get("included_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();

    let context = json!({
        "context_pack_version": 1,
        "long_context": request.long_context,
        "current_chapter": {
            "volume_title": request.volume_title,
            "volume_folder": volume_folder,
            "chapter_title": request.chapter_title,
            "chapter_id": request.chapter_id,
            "chapter_filename": request.chapter_filename,
            "chapter_index": request.chapter_index,
        },
        "outline_focus": outline_focus,
        "previous_chapters": previous,
        "tiered_summaries": summaries,
        "characters": characters,
        "relationships": relationships,
        "active_plot_threads": active_plot_threads,
        "timelines": timelines,
        "knowledge_conflicts": knowledge_conflicts,
        "budget_plan": {
            "context_window_hint_tokens": budget_plan.context_window_hint_tokens,
            "output_reserve_tokens": budget_plan.output_reserve_tokens,
            "safety_reserve_tokens": budget_plan.safety_reserve_tokens,
            "input_budget_tokens": budget_plan.input_budget_tokens,
            "previous_content_budget_chars": budget_plan.previous_content_budget_chars,
            "previous_source_chars": previous_source_chars,
            "previous_included_chars": previous_included_chars,
            "summary_budget_chars": budget_plan.summary_budget_chars,
            "summary_included_chars": summary_included_chars,
            "summary_item_chars": budget_plan.summary_item_chars,
            "summary_limit": budget_plan.summary_limit,
            "max_output_tokens": request.max_output_tokens.unwrap_or(32_000),
        },
        "usage_instruction": "写作前请优先依据 previous_chapters：content_mode=full_content 表示 tail_excerpt 字段内是完整前文章节，content_mode=tail_excerpt 表示只保留尾段。开头承接必须把最近章节当作连续正文来读；opening_bridge 是接缝规则和防复述约束，不是要求复刻上一章尾段关键词。arc_continuity 来自新结构化弧摘要，用于承接剧情进展、人物状态、未闭合伏笔、时间地点、风格语气和后续约束。角色外貌、说话风格、关系和伏笔必须以本上下文包为准。若缺少信息，再调用更细粒度工具补查。",
    });

    serde_json::to_string_pretty(&context).unwrap_or_else(|_| "{}".to_string())
}

/// 构建 ContextPackV2：在旧字段基础上增加章节契约、前文承接、缺口、来源和预算信息。
pub async fn build_chapter_context_pack(
    project_path: &str,
    request: ChapterContextRequest,
) -> serde_json::Value {
    let budget_plan = context_budget_plan(request.long_context, request.max_output_tokens);
    let legacy_text = build_legacy_chapter_context_pack(project_path, request.clone()).await;
    let legacy: serde_json::Value =
        serde_json::from_str(&legacy_text).unwrap_or_else(|_| json!({}));
    let volume_title = request.volume_title.as_deref().unwrap_or("");
    let volume_folder = request
        .volume_folder
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| sanitize_fs_name(volume_title));
    let previous = legacy
        .get("previous_chapters")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let summaries = legacy
        .get("tiered_summaries")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let arc_continuity = build_arc_continuity_from_summaries(&summaries);
    let characters = legacy
        .get("characters")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let active_plot_threads = legacy
        .get("active_plot_threads")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let relationships = legacy
        .get("relationships")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let timelines = legacy
        .get("timelines")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let knowledge_conflicts = legacy
        .get("knowledge_conflicts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut gaps = Vec::new();
    if previous.is_empty() {
        gaps.push(json!({
            "kind": "previous_chapters_missing",
            "severity": "warning",
            "message": "未读取到上一章正文，开头承接只能依赖大纲、摘要和角色状态。",
            "must_not_invent": true,
        }));
    }
    for character in &characters {
        let profile = character.get("profile").cloned().unwrap_or_default();
        let name = profile
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("未知角色");
        if profile.get("warning").is_some() {
            gaps.push(json!({
                "kind": "character_profile_missing",
                "severity": "warning",
                "name": name,
                "message": format!("知识库中缺少角色「{}」的精确档案，写作时不得补设定。", name),
                "must_not_invent": true,
            }));
        }
        if character.get("latest_state").is_none()
            || character.get("latest_state") == Some(&serde_json::Value::Null)
        {
            gaps.push(json!({
                "kind": "character_state_missing",
                "severity": "warning",
                "name": name,
                "message": format!("角色「{}」缺少最新状态快照，写作时应保守承接。", name),
                "must_not_invent": true,
            }));
        }
    }
    for conflict in &knowledge_conflicts {
        gaps.push(json!({
            "kind": "knowledge_conflict",
            "severity": conflict.get("severity").and_then(|value| value.as_str()).unwrap_or("blocked"),
            "category": conflict.get("category").cloned().unwrap_or(serde_json::Value::Null),
            "name": conflict.get("name").cloned().unwrap_or(serde_json::Value::Null),
            "message": conflict.get("message").cloned().unwrap_or_else(|| json!("知识库存在冲突事实，生成前应先人工确认。")),
            "source_refs": conflict.get("source_refs").cloned().unwrap_or(serde_json::Value::Null),
            "must_not_invent": true,
        }));
    }

    let outline_data = load_outline_data(project_path);
    let project_bible_source = read_project_bible(project_path);
    let project_bible = compact_project_bible(project_bible_source.as_ref());
    let chapter_contract =
        build_chapter_contract(outline_data.as_ref(), &request, &volume_folder, &mut gaps);
    let opening_bridge = build_opening_bridge(&previous);
    let continuity_facts = build_continuity_facts(
        &characters,
        &relationships,
        &active_plot_threads,
        &timelines,
    );
    let source_refs = json!({
        "project_bible": if project_bible_source.is_some() { json!("config/theme.yaml") } else { serde_json::Value::Null },
        "outline": if outline_data.is_some() { json!("outline.yaml") } else { serde_json::Value::Null },
        "previous_chapters": previous.iter().map(|item| {
            json!({
                "volume": item.get("volume"),
                "filename": item.get("filename"),
                "title": item.get("title"),
            })
        }).collect::<Vec<_>>(),
        "knowledge_categories": ["character", "relationship", "plot_thread", "timeline"],
        "summaries": summaries.iter().map(|item| {
            json!({
                "id": item.get("id"),
                "title": item.get("title"),
                "tier": item.get("tier"),
                "range": item.get("range"),
            })
        }).collect::<Vec<_>>(),
    });
    let style_directives =
        build_style_directives(None, &request.active_skill_ids, &chapter_contract);
    let previous_source_chars = previous
        .iter()
        .filter_map(|item| item.get("content_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();
    let previous_included_chars = previous
        .iter()
        .filter_map(|item| item.get("included_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();
    let summary_included_chars = summaries
        .iter()
        .filter_map(|item| item.get("included_chars").and_then(|value| value.as_u64()))
        .map(|value| value as usize)
        .sum::<usize>();
    let mut context = legacy.as_object().cloned().unwrap_or_default();
    context.insert("context_pack_version".to_string(), json!(2));
    context.insert(
        "schema".to_string(),
        json!("novel_ai_writer.context_pack.v2"),
    );
    context.insert("chapter_contract".to_string(), chapter_contract);
    context.insert("opening_bridge".to_string(), opening_bridge);
    context.insert("continuity_facts".to_string(), json!(continuity_facts));
    context.insert("project_bible".to_string(), project_bible);
    context.insert("context_gaps".to_string(), json!(gaps));
    context.insert("arc_continuity".to_string(), json!(arc_continuity));
    context.insert(
        "knowledge_conflicts".to_string(),
        json!(knowledge_conflicts),
    );
    context.insert("style_directives".to_string(), style_directives);
    context.insert("source_refs".to_string(), source_refs);
    context.insert("legacy".to_string(), legacy);
    context.insert(
        "usage_instruction".to_string(),
        json!("写作前请优先读取 project_bible、chapter_contract、previous_chapters、opening_bridge 与 arc_continuity；previous_chapters 若提供 full_content，应作为连续正文阅读；opening_bridge 用于接缝策略和防复述约束，不是复刻上一章尾段关键词；arc_continuity 来自新结构化弧摘要，用于承接剧情进展、人物状态、未闭合伏笔、时间地点、风格语气和后续约束；project_bible 来自初始化时确认的全书方向；continuity_facts 是不可违背事实源；knowledge_conflicts 与 context_gaps 中标记 must_not_invent 的信息不得自行补设定。旧字段保留在 legacy 和同名顶层字段中用于兼容。"),
    );
    let context_without_budget = serde_json::Value::Object(context.clone());
    let (estimated_chars, estimated_tokens, context_hash) =
        context_pack_metrics(&context_without_budget);
    context.insert(
        "budget".to_string(),
        json!({
            "estimated_chars": estimated_chars,
            "estimated_tokens": estimated_tokens,
            "context_window_hint_tokens": budget_plan.context_window_hint_tokens,
            "output_reserve_tokens": budget_plan.output_reserve_tokens,
            "safety_reserve_tokens": budget_plan.safety_reserve_tokens,
            "input_budget_tokens": budget_plan.input_budget_tokens,
            "max_output_tokens": request.max_output_tokens.unwrap_or(32_000),
            "previous_content_budget_chars": budget_plan.previous_content_budget_chars,
            "previous_source_chars": previous_source_chars,
            "previous_included_chars": previous_included_chars,
            "summary_budget_chars": budget_plan.summary_budget_chars,
            "summary_included_chars": summary_included_chars,
            "summary_item_chars": budget_plan.summary_item_chars,
            "summary_limit": budget_plan.summary_limit,
            "usage_ratio": (estimated_tokens as f64) / (budget_plan.context_window_hint_tokens as f64),
            "input_budget_usage_ratio": (estimated_tokens as f64) / (budget_plan.input_budget_tokens.max(1) as f64),
            "truncation_risk": estimated_tokens > budget_plan.input_budget_tokens.saturating_mul(92) / 100,
            "long_context": request.long_context,
            "hash": context_hash,
        }),
    );

    serde_json::Value::Object(context)
}

/// 构建确定性的写作上下文包，供模型工具调用和非工具模型降级路径使用。
pub async fn prepare_chapter_context(project_path: &str, request: ChapterContextRequest) -> String {
    let context = build_chapter_context_pack(project_path, request).await;
    serde_json::to_string_pretty(&context).unwrap_or_else(|_| "{}".to_string())
}

/// 仅预览当前章节上下文，不调用模型。前端用它在生成前展示契约、缺口和预算。
#[tauri::command]
pub async fn preview_chapter_context(
    app: tauri::AppHandle,
    project_path: String,
    volume_title: Option<String>,
    volume_folder: Option<String>,
    chapter_title: Option<String>,
    chapter_id: Option<String>,
    chapter_filename: Option<String>,
    chapter_index: Option<usize>,
    involved_characters: Option<Vec<String>>,
    llm_long_context_enabled: Option<bool>,
    max_output_tokens: Option<u32>,
    active_skill_ids: Option<Vec<String>>,
) -> Result<GenericResult, String> {
    let long_context = llm_long_context_enabled.unwrap_or(false);
    let request = ChapterContextRequest {
        volume_title,
        volume_folder,
        chapter_title,
        chapter_id,
        chapter_filename,
        chapter_index,
        involved_characters: involved_characters.unwrap_or_default(),
        max_previous_chapters: if long_context {
            match chapter_index.unwrap_or(1) {
                idx if idx > 80 => 80,
                idx if idx > 40 => 64,
                idx if idx > 10 => 40,
                _ => 8,
            }
        } else if chapter_index.unwrap_or(1) > 2 {
            3
        } else {
            1
        },
        include_summaries: true,
        long_context,
        max_output_tokens,
        active_skill_ids: active_skill_ids.unwrap_or_default(),
    };

    let mut context = build_chapter_context_pack(&project_path, request.clone()).await;
    if let Some(object) = context.as_object_mut() {
        if let Some(contract) = object.get("chapter_contract").cloned() {
            object.insert(
                "style_directives".to_string(),
                build_style_directives(Some(&app), &request.active_skill_ids, &contract),
            );
        }
    }
    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string_pretty(&context).unwrap_or_else(|_| "{}".to_string())),
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::commands::character_state::{
        batch_save_character_states, CharacterStateDetail, CharacterStateSnapshot,
    };
    use crate::commands::knowledge::{write_knowledge_entries, KnowledgeEntryData};
    use crate::commands::summaries::{
        write_summary_store, StructuredArcSummary, TieredSummary, TieredSummaryStore,
    };

    fn temp_project_dir() -> std::path::PathBuf {
        static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let counter = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "novel-ai-writer-context-test-{}-{}-{}",
            std::process::id(),
            suffix,
            counter
        ))
    }

    #[test]
    fn opening_bridge_reports_gap_without_previous_chapter() {
        let bridge = build_opening_bridge(&[]);

        assert_eq!(bridge["available"], json!(false));
        assert!(bridge["gap"].as_str().unwrap_or("").contains("上一章"));
    }

    #[test]
    fn context_hash_is_stable_for_same_input() {
        let first = stable_hash_hex("same context");
        let second = stable_hash_hex("same context");
        let different = stable_hash_hex("other context");

        assert_eq!(first, second);
        assert_ne!(first, different);
    }

    #[test]
    fn context_pack_hash_and_estimate_include_v2_fields() {
        let original = json!({
            "legacy": {"previous_chapters": []},
            "chapter_contract": {"required_beats": ["约定的相遇"]},
            "continuity_facts": ["主角左臂受伤"],
            "usage_instruction": "遵守章节契约和连续性事实"
        });
        let changed = json!({
            "legacy": {"previous_chapters": []},
            "chapter_contract": {"required_beats": ["约定的相遇"]},
            "continuity_facts": ["主角左臂已痊愈，不能沿用旧伤"],
            "usage_instruction": "遵守章节契约和连续性事实"
        });

        let (original_chars, _, original_hash) = context_pack_metrics(&original);
        let (changed_chars, _, changed_hash) = context_pack_metrics(&changed);

        assert_ne!(original_hash, changed_hash);
        assert!(changed_chars > original_chars);
    }

    #[test]
    fn structured_style_guide_becomes_executable_directives() {
        let style_guide = json!({
            "schema_version": 3,
            "style_portrait": ["use close viewpoint with concrete sensory pressure"],
            "pacing_model": ["pause before a reversal, then shorten the exchange"],
            "sentence_rhythm": ["mix clipped judgment sentences with medium sensory sentences"],
            "paragraph_texture": ["keep paragraphs grouped by action beat, not exposition blocks"],
            "punctuation_habits": ["use commas for pressure pauses and avoid excessive exclamation"],
            "diction_lexicon": ["prefer hard tactile verbs and restrained court terms"],
            "imagery_motifs": ["reuse rain, lamp-shadow, and cold metal as emotional anchors"],
            "narrative_distance": ["stay close to the protagonist's immediate judgment"],
            "dialogue_fingerprint": ["let replies answer the subtext before the literal question"],
            "scene_entry_exit": ["open on a visible consequence, close on changed object state"],
            "transition_formulas": ["transition through action aftermath instead of summary"],
            "prose_do_rules": ["draft by imitating cadence before explaining motive"],
            "prose_avoid_rules": ["do not copy source names or plot facts"],
            "micro_examples": [{
                "text": "雨沿着檐角坠下来，她把灯拨暗了一寸。",
                "technique": "short sensory beat before judgment",
                "transfer_rule": "reuse cadence and sensory pressure only",
                "source_chapter": 9
            }],
            "emotion_modules": [{
                "title": "withheld grief",
                "principles": ["emotion follows action"],
                "execution_rules": ["show grief through failed action"],
                "source_chapters": [4]
            }],
            "character_methods": [{
                "title": "choice-first portrait",
                "execution_rules": ["reveal status by refusal"],
                "source_chapters": [5]
            }],
            "dialogue_methods": [{
                "title": "loaded silence",
                "execution_rules": ["answer the hidden threat, not literal words"],
                "source_chapters": [6]
            }],
            "ending_hook_model": ["end on a changed object state"],
            "banned_writing_patterns": ["do not explain the technique in prose"]
        })
        .to_string();
        let mut executable_rules = Vec::new();
        let mut banned_phrases = Vec::new();
        let mut pacing_suggestions = Vec::new();
        let mut emotion_methods = Vec::new();
        let mut sources = Vec::new();

        let applied = apply_structured_style_guide(
            &style_guide,
            "skill-1",
            &mut executable_rules,
            &mut banned_phrases,
            &mut pacing_suggestions,
            &mut emotion_methods,
            &mut sources,
        );

        assert!(applied);
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("style portrait")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("sentence rhythm")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("paragraph texture")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("dialogue fingerprint")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("micro example ch9")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("reveal status")));
        assert!(executable_rules
            .iter()
            .any(|rule| rule.contains("hidden threat")));
        assert!(pacing_suggestions
            .iter()
            .any(|rule| rule.contains("pause before")));
        assert!(pacing_suggestions
            .iter()
            .any(|rule| rule.contains("changed object")));
        assert!(pacing_suggestions
            .iter()
            .any(|rule| rule.contains("scene entry/exit")));
        assert!(pacing_suggestions
            .iter()
            .any(|rule| rule.contains("transition")));
        assert!(emotion_methods
            .iter()
            .any(|rule| rule.contains("failed action")));
        assert!(banned_phrases
            .iter()
            .any(|rule| rule.contains("do not copy source names")));
        assert!(banned_phrases
            .iter()
            .any(|rule| rule.contains("do not explain the technique in prose")));
        assert_eq!(sources[0]["source"], json!("style_guide_v3"));
    }

    #[test]
    fn chapter_contract_matches_by_index_when_title_is_missing() {
        let outline = OutlineData {
            title: "测试书".to_string(),
            total_target_chapters: 3,
            volumes: vec![OutlineNodeData {
                id: "vol-1".to_string(),
                level: 1,
                title: "第一卷 烟雨".to_string(),
                summary: "卷一主线".to_string(),
                status: "in_progress".to_string(),
                key_events: Vec::new(),
                characters_involved: Vec::new(),
                custom_requirements: String::new(),
                children: vec![
                    OutlineNodeData {
                        id: "ch-1".to_string(),
                        level: 2,
                        title: "第一章 雨夜".to_string(),
                        summary: "林照抵达城北水闸。".to_string(),
                        status: "completed".to_string(),
                        key_events: vec!["林照抵达水闸".to_string()],
                        characters_involved: vec!["林照".to_string()],
                        custom_requirements: String::new(),
                        children: Vec::new(),
                    },
                    OutlineNodeData {
                        id: "ch-2".to_string(),
                        level: 2,
                        title: "第二章 换防".to_string(),
                        summary: "沈砚发现守卫已经换防。".to_string(),
                        status: "not_started".to_string(),
                        key_events: vec!["沈砚确认换防".to_string()],
                        characters_involved: vec!["沈砚".to_string()],
                        custom_requirements: "保持紧张节奏".to_string(),
                        children: Vec::new(),
                    },
                ],
            }],
        };
        let request = ChapterContextRequest {
            volume_title: Some("第一卷".to_string()),
            chapter_title: Some("导出文件名不等于章节标题".to_string()),
            chapter_index: Some(2),
            ..Default::default()
        };
        let mut gaps = Vec::new();

        let contract = build_chapter_contract(Some(&outline), &request, "第一卷_烟雨", &mut gaps);

        assert_eq!(contract["outline_status"]["matched"], json!(true));
        assert_eq!(
            contract["outline_status"]["chapter_title"],
            json!("第二章 换防")
        );
        assert_eq!(contract["required_beats"][0], json!("沈砚确认换防"));
        assert!(contract["emotional_target"]
            .as_str()
            .unwrap_or("")
            .contains("紧张"));
        assert!(gaps.is_empty());
    }

    #[test]
    fn chapter_contract_excludes_metadata_from_required_beats() {
        let lines = vec![
            "初始化锚点：true".to_string(),
            "章节功能：开篇确立关系".to_string(),
            "关键事件：掌门设下禁制；二人被软禁密室".to_string(),
            "章尾钩子：兽潮来袭".to_string(),
            "本章禁写：不能提前和解".to_string(),
        ];

        let beats = extract_custom_required_beats(&lines);

        assert_eq!(beats, vec!["掌门设下禁制", "二人被软禁密室"]);
    }

    #[test]
    fn current_position_uses_outline_order_when_volume_has_no_files() {
        let outline = OutlineData {
            title: "测试书".to_string(),
            total_target_chapters: 3,
            volumes: vec![
                OutlineNodeData {
                    id: "vol-1".to_string(),
                    level: 1,
                    title: "第一卷".to_string(),
                    summary: String::new(),
                    status: String::new(),
                    key_events: Vec::new(),
                    characters_involved: Vec::new(),
                    custom_requirements: String::new(),
                    children: Vec::new(),
                },
                OutlineNodeData {
                    id: "vol-2".to_string(),
                    level: 1,
                    title: "第二卷".to_string(),
                    summary: String::new(),
                    status: String::new(),
                    key_events: Vec::new(),
                    characters_involved: Vec::new(),
                    custom_requirements: String::new(),
                    children: Vec::new(),
                },
                OutlineNodeData {
                    id: "vol-3".to_string(),
                    level: 1,
                    title: "第三卷".to_string(),
                    summary: String::new(),
                    status: String::new(),
                    key_events: Vec::new(),
                    characters_involved: Vec::new(),
                    custom_requirements: String::new(),
                    children: Vec::new(),
                },
            ],
        };
        let chapters = vec![
            ChapterEntry {
                filename: "001.md".to_string(),
                title: "第一章".to_string(),
                volume: "第一卷".to_string(),
            },
            ChapterEntry {
                filename: "002.md".to_string(),
                title: "第二章".to_string(),
                volume: "第一卷".to_string(),
            },
            ChapterEntry {
                filename: "001.md".to_string(),
                title: "第三卷第一章".to_string(),
                volume: "第三卷".to_string(),
            },
        ];
        let request = ChapterContextRequest {
            volume_title: Some("第二卷".to_string()),
            volume_folder: Some("第二卷".to_string()),
            chapter_index: Some(1),
            ..Default::default()
        };

        let current_pos = infer_current_chapter_global_position(
            &chapters,
            &request,
            Some(&outline),
            "第二卷",
            "第二卷",
            "第一章",
        );
        let selected = select_previous_chapters(chapters.len(), current_pos, 3, false);

        assert_eq!(current_pos, 2);
        assert_eq!(selected, vec![(0, "recent"), (1, "recent")]);
    }

    #[test]
    fn context_chapter_order_follows_outline_sequence() {
        let outline = OutlineData {
            title: "测试书".to_string(),
            total_target_chapters: 4,
            volumes: vec![
                OutlineNodeData {
                    id: "vol-1".to_string(),
                    level: 1,
                    title: "第一卷".to_string(),
                    summary: String::new(),
                    status: String::new(),
                    key_events: Vec::new(),
                    characters_involved: Vec::new(),
                    custom_requirements: String::new(),
                    children: vec![
                        OutlineNodeData {
                            id: "ch-9".to_string(),
                            level: 2,
                            title: "第九章 雨夜".to_string(),
                            summary: String::new(),
                            status: String::new(),
                            key_events: Vec::new(),
                            characters_involved: Vec::new(),
                            custom_requirements: String::new(),
                            children: Vec::new(),
                        },
                        OutlineNodeData {
                            id: "ch-10".to_string(),
                            level: 2,
                            title: "第十章 破局".to_string(),
                            summary: String::new(),
                            status: String::new(),
                            key_events: Vec::new(),
                            characters_involved: Vec::new(),
                            custom_requirements: String::new(),
                            children: Vec::new(),
                        },
                    ],
                },
                OutlineNodeData {
                    id: "vol-2".to_string(),
                    level: 1,
                    title: "第二卷".to_string(),
                    summary: String::new(),
                    status: String::new(),
                    key_events: Vec::new(),
                    characters_involved: Vec::new(),
                    custom_requirements: String::new(),
                    children: vec![OutlineNodeData {
                        id: "ch-11".to_string(),
                        level: 2,
                        title: "第十一章 新局".to_string(),
                        summary: String::new(),
                        status: String::new(),
                        key_events: Vec::new(),
                        characters_involved: Vec::new(),
                        custom_requirements: String::new(),
                        children: Vec::new(),
                    }],
                },
            ],
        };
        let chapters = vec![
            ChapterEntry {
                filename: "第十一章 新局.md".to_string(),
                title: "第十一章 新局".to_string(),
                volume: "第二卷".to_string(),
            },
            ChapterEntry {
                filename: "第十章 破局.md".to_string(),
                title: "第十章 破局".to_string(),
                volume: "第一卷".to_string(),
            },
            ChapterEntry {
                filename: "第九章 雨夜.md".to_string(),
                title: "第九章 雨夜".to_string(),
                volume: "第一卷".to_string(),
            },
        ];

        let ordered = order_chapters_for_context(chapters, Some(&outline));
        let titles = ordered
            .iter()
            .map(|chapter| chapter.title.as_str())
            .collect::<Vec<_>>();

        assert_eq!(titles, vec!["第九章 雨夜", "第十章 破局", "第十一章 新局"]);
    }

    #[test]
    fn filename_like_chapter_id_does_not_match_across_volumes() {
        let chapters = vec![
            ChapterEntry {
                filename: "001.md".to_string(),
                title: "第一卷第一章".to_string(),
                volume: "第一卷".to_string(),
            },
            ChapterEntry {
                filename: "002.md".to_string(),
                title: "第一卷第二章".to_string(),
                volume: "第一卷".to_string(),
            },
            ChapterEntry {
                filename: "001.md".to_string(),
                title: "第二卷第一章".to_string(),
                volume: "第二卷".to_string(),
            },
        ];
        let request = ChapterContextRequest {
            volume_title: Some("第二卷".to_string()),
            volume_folder: Some("第二卷".to_string()),
            chapter_id: Some("001".to_string()),
            chapter_title: Some("第二卷第一章".to_string()),
            chapter_index: Some(1),
            ..Default::default()
        };

        let current_pos = infer_current_chapter_global_position(
            &chapters,
            &request,
            None,
            "第二卷",
            "第二卷",
            "第二卷第一章",
        );
        let selected = select_previous_chapters(chapters.len(), current_pos, 3, false);

        assert_eq!(current_pos, 2);
        assert_eq!(selected, vec![(0, "recent"), (1, "recent")]);
    }

    #[tokio::test]
    async fn context_pack_v2_keeps_legacy_fields_and_reports_gaps() {
        let dir = temp_project_dir();
        std::fs::create_dir_all(&dir).unwrap();

        let request = ChapterContextRequest {
            volume_title: Some("第一卷".to_string()),
            chapter_title: Some("第一章".to_string()),
            chapter_index: Some(1),
            max_previous_chapters: 1,
            include_summaries: true,
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let gaps = context["context_gaps"].as_array().unwrap();

        assert_eq!(context["context_pack_version"], json!(2));
        assert_eq!(context["schema"], json!("novel_ai_writer.context_pack.v2"));
        assert!(context.get("previous_chapters").is_some());
        assert!(context.get("legacy").is_some());
        assert!(context.get("chapter_contract").is_some());
        assert!(context.get("opening_bridge").is_some());
        assert!(context.get("budget").is_some());
        assert!(gaps.iter().any(|gap| gap["kind"] == "outline_missing"));
        assert!(gaps
            .iter()
            .any(|gap| gap["kind"] == "previous_chapters_missing"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn context_pack_reads_previous_volume_for_new_volume_opening() {
        let dir = temp_project_dir();
        let volume_dir = dir.join("chapters").join("第一卷");
        std::fs::create_dir_all(&volume_dir).unwrap();
        std::fs::write(
            volume_dir.join("001.md"),
            "# 第一章\n第一卷第一章的旧事已经落定。",
        )
        .unwrap();
        std::fs::write(
            volume_dir.join("002.md"),
            "# 第二章\n第一卷第二章结尾，铜铃在雨夜响起。",
        )
        .unwrap();

        let request = ChapterContextRequest {
            volume_title: Some("第二卷".to_string()),
            volume_folder: Some("第二卷".to_string()),
            chapter_title: Some("第一章 新局".to_string()),
            chapter_index: Some(1),
            max_previous_chapters: 3,
            include_summaries: false,
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let previous = context["previous_chapters"].as_array().unwrap();

        assert_eq!(previous.len(), 2);
        assert_eq!(previous[0]["volume"], json!("第一卷"));
        assert_eq!(previous[0]["chapter_index"], json!(1));
        assert_eq!(previous[0]["global_chapter_index"], json!(1));
        assert_eq!(previous[1]["volume"], json!("第一卷"));
        assert_eq!(previous[1]["chapter_index"], json!(2));
        assert_eq!(previous[1]["global_chapter_index"], json!(2));
        assert_eq!(previous[1]["selection_scope"], json!("full_book"));
        assert_eq!(
            previous[1]["relative_to_current_volume"],
            json!("cross_volume")
        );
        assert!(context["opening_bridge"]["previous_tail_excerpt"]
            .as_str()
            .unwrap_or("")
            .contains("铜铃在雨夜响起"));
        assert!(context["opening_bridge"]["continuity_rule"]
            .as_str()
            .unwrap_or("")
            .contains("连续正文"));
        assert!(!context["opening_bridge"]["must_not_repeat"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(!context["opening_bridge"]["recommended_opening_moves"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(!context["opening_bridge"]["forbidden_opening_moves"]
            .as_array()
            .unwrap()
            .is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn long_context_includes_full_previous_chapter_when_budget_allows() {
        let dir = temp_project_dir();
        let volume_dir = dir.join("chapters").join("第一卷");
        std::fs::create_dir_all(&volume_dir).unwrap();
        let previous_content = format!(
            "# 第一章\n{}\n结尾：铜铃在雨夜响起。",
            "完整正文锚点。".repeat(600)
        );
        std::fs::write(volume_dir.join("001.md"), &previous_content).unwrap();

        let request = ChapterContextRequest {
            volume_title: Some("第一卷".to_string()),
            volume_folder: Some("第一卷".to_string()),
            chapter_title: Some("第二章".to_string()),
            chapter_index: Some(2),
            max_previous_chapters: 1,
            include_summaries: false,
            long_context: true,
            max_output_tokens: Some(32_000),
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let previous = context["previous_chapters"].as_array().unwrap();

        assert_eq!(previous.len(), 1);
        assert_eq!(previous[0]["content_mode"], json!("full_content"));
        assert_eq!(
            previous[0]["included_chars"],
            json!(previous_content.chars().count())
        );
        assert!(previous[0]["tail_excerpt"]
            .as_str()
            .unwrap_or("")
            .contains("完整正文锚点"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn previous_content_budget_prioritizes_recent_full_chapter() {
        let dir = temp_project_dir();
        let volume_dir = dir.join("chapters").join("第一卷");
        std::fs::create_dir_all(&volume_dir).unwrap();
        for chapter in 1..=10 {
            let marker = format!("CH{:02}-RECENT-MARKER", chapter);
            let content = format!(
                "# 第{}章\n{}\n{}",
                chapter,
                marker,
                "长正文。".repeat(60_000)
            );
            std::fs::write(volume_dir.join(format!("{:03}.md", chapter)), content).unwrap();
        }

        let request = ChapterContextRequest {
            volume_title: Some("第一卷".to_string()),
            volume_folder: Some("第一卷".to_string()),
            chapter_title: Some("第十一章".to_string()),
            chapter_index: Some(11),
            max_previous_chapters: 8,
            include_summaries: false,
            long_context: true,
            // 故意扩大输出预留，压缩输入预算，验证最近章节优先于旧检查点。
            max_output_tokens: Some(500_000),
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let previous = context["previous_chapters"].as_array().unwrap();
        let latest = previous
            .iter()
            .find(|item| item["global_chapter_index"] == json!(10))
            .expect("latest previous chapter should be selected");

        assert_eq!(latest["content_mode"], json!("full_content"));
        assert!(latest["tail_excerpt"]
            .as_str()
            .unwrap_or("")
            .contains("CH10-RECENT-MARKER"));
        assert!(previous.iter().any(|item| {
            item["selection_reason"] == json!("foundation")
                && item["content_mode"] == json!("omitted_budget_exhausted")
        }));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn context_pack_injects_project_bible_from_initial_theme() {
        let dir = temp_project_dir();
        let config_dir = dir.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("theme.yaml"),
            r#"
title: 双姝临朝
genre: 穿越重生·古代权谋
core_conflict: 双女主在前世敌对和今世朝堂危机之间寻找新秩序。
plot_outline: 第一卷重生破局，第二卷夺回朝局主动权，最终重塑朝堂规则。
themes:
  - 信任重建
  - 权力代价
ending_direction: 双姝共同临朝，以制度而非私怨收束终局。
protagonist_arc: 从互相猜忌到共同承担天下秩序。
forbidden_moves:
  - 不能让前世仇恨无代价消失
volumes:
  - title: 第一卷
    role: 重生开局与临时结盟
    summary: 双女主确认危机来源。
    ending_handoff: 兽潮危机转入朝堂追查。
    forbidden_moves:
      - 不能提前彻底和解
"#,
        )
        .unwrap();

        let context =
            build_chapter_context_pack(dir.to_str().unwrap(), ChapterContextRequest::default())
                .await;

        assert_eq!(context["project_bible"]["available"], json!(true));
        assert_eq!(context["project_bible"]["title"], json!("双姝临朝"));
        assert_eq!(
            context["project_bible"]["genre"],
            json!("穿越重生·古代权谋")
        );
        assert!(context["project_bible"]["core_conflict"]
            .as_str()
            .unwrap_or("")
            .contains("前世敌对"));
        assert!(context["project_bible"]["themes"]
            .as_array()
            .unwrap()
            .contains(&json!("信任重建")));
        assert_eq!(
            context["source_refs"]["project_bible"],
            json!("config/theme.yaml")
        );
        assert!(context["usage_instruction"]
            .as_str()
            .unwrap_or("")
            .contains("初始化时确认的全书方向"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn context_pack_reads_latest_state_written_after_delta() {
        let dir = temp_project_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let character = KnowledgeEntryData {
            id: "char-linzhao".to_string(),
            category: "character".to_string(),
            name: "林照".to_string(),
            description: "城北水闸的巡夜人。".to_string(),
            attributes: HashMap::new(),
            source_refs: Vec::new(),
            confidence: 1.0,
            status: "confirmed".to_string(),
            first_appearance: "第一卷 - 第一章".to_string(),
            last_updated: "2026-07-02 12:00:00".to_string(),
            related_entries: Vec::new(),
        };
        write_knowledge_entries(dir.to_str().unwrap(), &[character]).unwrap();
        let states = vec![CharacterStateSnapshot {
            character_id: "char-linzhao".to_string(),
            character_name: "林照".to_string(),
            chapter_ref: "第一卷 - 第一章".to_string(),
            snapshot: CharacterStateDetail {
                emotional_state: String::new(),
                physical_state: String::new(),
                power_level: String::new(),
                key_possessions: Vec::new(),
                location: "城北水闸".to_string(),
                current_goals: vec!["守住水闸到天亮".to_string()],
                secrets_known: Vec::new(),
            },
            created_at: String::new(),
        }];
        batch_save_character_states(
            dir.to_string_lossy().to_string(),
            serde_json::to_string(&states).unwrap(),
        )
        .await
        .unwrap();
        write_summary_store(
            dir.to_str().unwrap(),
            &TieredSummaryStore {
                summaries: vec![TieredSummary {
                    id: "state-delta-test".to_string(),
                    volume: "第一卷".to_string(),
                    tier: 1,
                    start_chapter: 1,
                    end_chapter: 1,
                    title: "第一章 写后状态简报".to_string(),
                    content: "写后确认状态摘要：林照抵达城北水闸，并决定守住水闸到天亮。"
                        .to_string(),
                    created_at: "2026-07-02 12:00:00".to_string(),
                    sub_summary_ids: Vec::new(),
                    updated_at: "2026-07-02 12:00:00".to_string(),
                    source_refs: Vec::new(),
                    source_hash: String::new(),
                    status: "unknown".to_string(),
                    stale_reason: None,
                    structured: Some(StructuredArcSummary {
                        schema_version: 1,
                        narrative_progress: vec!["林照抵达城北水闸并接手守夜。".to_string()],
                        character_state_changes: vec![
                            "林照当前目标变为守住水闸到天亮。".to_string(),
                        ],
                        unresolved_hooks: vec!["水闸异常声源仍未查明。".to_string()],
                        resolved_hooks: Vec::new(),
                        timeline_and_locations: vec![
                            "第一章夜间，地点固定在城北水闸。".to_string(),
                        ],
                        tonal_continuity: vec!["保持雨夜巡查的压迫感。".to_string()],
                        continuity_constraints: vec![
                            "第二章不能让林照突然离开水闸且无人接手。".to_string(),
                        ],
                        parent_merge_notes: vec!["合并上级摘要时保留水闸异常伏笔。".to_string()],
                        next_writing_focus: vec!["承接水闸异常声源。".to_string()],
                    }),
                }],
            },
        )
        .unwrap();

        let request = ChapterContextRequest {
            volume_title: Some("第一卷".to_string()),
            chapter_title: Some("第二章".to_string()),
            chapter_index: Some(2),
            involved_characters: vec!["林照".to_string()],
            max_previous_chapters: 1,
            include_summaries: true,
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let latest_state = &context["characters"][0]["latest_state"];

        assert_eq!(latest_state["character_name"], json!("林照"));
        assert_eq!(latest_state["snapshot"]["location"], json!("城北水闸"));
        assert_eq!(
            latest_state["snapshot"]["current_goals"][0],
            json!("守住水闸到天亮")
        );
        assert_eq!(
            context["tiered_summaries"][0]["title"],
            json!("第一章 写后状态简报")
        );
        assert!(context["tiered_summaries"][0]["content"]
            .as_str()
            .unwrap_or("")
            .contains("林照抵达城北水闸"));
        assert!(
            context["tiered_summaries"][0]["structured"]["unresolved_hooks"][0]
                .as_str()
                .unwrap_or("")
                .contains("水闸异常")
        );
        assert!(context["arc_continuity"][0]["continuity_constraints"][0]
            .as_str()
            .unwrap_or("")
            .contains("不能让林照突然离开水闸"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn context_pack_excludes_candidate_knowledge_from_continuity_facts() {
        let dir = temp_project_dir();
        std::fs::create_dir_all(&dir).unwrap();

        let confirmed = KnowledgeEntryData {
            id: "char-confirmed".to_string(),
            category: "character".to_string(),
            name: "Confirmed Hero".to_string(),
            description: "Confirmed profile.".to_string(),
            attributes: HashMap::new(),
            source_refs: vec![json!({
                "chapter": "Volume 1 - Chapter 1",
                "visibility": "confirmed",
                "confidence": 1.0,
            })],
            confidence: 1.0,
            status: "confirmed".to_string(),
            first_appearance: "Volume 1 - Chapter 1".to_string(),
            last_updated: "2026-07-02 12:00:00".to_string(),
            related_entries: Vec::new(),
        };
        let candidate = KnowledgeEntryData {
            id: "char-candidate".to_string(),
            category: "character".to_string(),
            name: "Candidate Hero".to_string(),
            description: "Unconfirmed profile.".to_string(),
            attributes: HashMap::new(),
            source_refs: vec![json!({
                "chapter": "Volume 1 - Chapter 1",
                "visibility": "candidate",
                "confidence": 0.6,
            })],
            confidence: 0.6,
            status: "candidate".to_string(),
            first_appearance: "Volume 1 - Chapter 1".to_string(),
            last_updated: "2026-07-02 12:00:00".to_string(),
            related_entries: Vec::new(),
        };
        write_knowledge_entries(dir.to_str().unwrap(), &[confirmed, candidate]).unwrap();

        let request = ChapterContextRequest {
            involved_characters: vec!["Confirmed Hero".to_string(), "Candidate Hero".to_string()],
            max_previous_chapters: 1,
            include_summaries: true,
            ..Default::default()
        };

        let context = build_chapter_context_pack(dir.to_str().unwrap(), request).await;
        let facts = context["continuity_facts"].as_array().unwrap();
        let names = facts
            .iter()
            .filter_map(|fact| fact.get("name").and_then(|value| value.as_str()))
            .collect::<Vec<_>>();

        assert!(names.contains(&"Confirmed Hero"));
        assert!(!names.contains(&"Candidate Hero"));
        assert!(facts
            .iter()
            .all(|fact| fact["status"] == json!("confirmed")));
        assert!(context["characters"]
            .as_array()
            .unwrap()
            .iter()
            .any(|character| {
                character["profile"]["name"] == json!("Candidate Hero")
                    && character["profile"].get("warning").is_some()
            }));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn context_pack_reports_conflicted_knowledge_as_blocking_gap() {
        let dir = temp_project_dir();
        std::fs::create_dir_all(&dir).unwrap();

        let mut attributes = HashMap::new();
        attributes.insert(
            "conflict_reason".to_string(),
            json!("Two confirmed sources disagree about the relic owner."),
        );
        attributes.insert("conflict_with".to_string(), json!("item-old-owner"));

        let conflicted = KnowledgeEntryData {
            id: "item-relic".to_string(),
            category: "item".to_string(),
            name: "Moon Relic".to_string(),
            description: "Owner is inconsistent across chapters.".to_string(),
            attributes,
            source_refs: vec![json!({
                "chapter": "Volume 1 - Chapter 2",
                "visibility": "conflicted",
                "confidence": 0.4,
            })],
            confidence: 0.4,
            status: "conflicted".to_string(),
            first_appearance: "Volume 1 - Chapter 2".to_string(),
            last_updated: "2026-07-02 12:00:00".to_string(),
            related_entries: Vec::new(),
        };
        write_knowledge_entries(dir.to_str().unwrap(), &[conflicted]).unwrap();

        let context =
            build_chapter_context_pack(dir.to_str().unwrap(), ChapterContextRequest::default())
                .await;
        let conflicts = context["knowledge_conflicts"].as_array().unwrap();
        let gaps = context["context_gaps"].as_array().unwrap();

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0]["name"], json!("Moon Relic"));
        assert_eq!(conflicts[0]["status"], json!("conflicted"));
        assert!(gaps.iter().any(|gap| {
            gap["kind"] == json!("knowledge_conflict")
                && gap["severity"] == json!("blocked")
                && gap["name"] == json!("Moon Relic")
        }));

        let _ = std::fs::remove_dir_all(dir);
    }
}
