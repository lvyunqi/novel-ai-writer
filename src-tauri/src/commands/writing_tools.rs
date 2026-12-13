//! Run-scoped, read-only tools. This layer has no dependencies on the UI,
//! model provider or Tauri event loop.
use super::agent_context::WritingContext;
use super::knowledge::search_entries;
use super::story_memory::is_active_thread;
use serde::Serialize;
use serde_json::{json, Value};

use super::novel_search::search_scoped;
use super::story_scope::StoryScope;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchStatus {
    Found,
    Empty,
    Failed,
    InvalidQuery,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchOutcome {
    pub hits: Vec<Value>,
    pub attempts: usize,
    pub status: SearchStatus,
    pub query: String,
    pub fallback_query: Option<String>,
    pub error: Option<String>,
}

impl SearchOutcome {
    pub fn is_evidence_ready(&self) -> bool {
        matches!(self.status, SearchStatus::Found)
    }

    pub fn as_tool_result(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }
}

/// Search using the requested query and one shorter fallback query.
///
/// The scope is always passed to the retrieval layer. An empty result and an
/// execution error remain distinguishable so the Agent can decide whether it
/// has evidence or needs another plan.
pub async fn search_with_recovery(
    project_path: &str,
    scope: &StoryScope,
    query: &str,
    fallback_query: &str,
    limit: usize,
) -> SearchOutcome {
    let query = query.trim().to_string();
    let fallback = fallback_query.trim().to_string();
    if query.is_empty() && fallback.is_empty() {
        return SearchOutcome {
            hits: Vec::new(),
            attempts: 0,
            status: SearchStatus::InvalidQuery,
            query,
            fallback_query: (!fallback.is_empty()).then_some(fallback),
            error: Some("缺少 query 参数".to_string()),
        };
    }

    let mut attempts = 0;
    let mut last_error = None;
    let fallback = if query.eq_ignore_ascii_case(&fallback) {
        String::new()
    } else {
        fallback
    };
    for candidate in [query.as_str(), fallback.as_str()]
        .into_iter()
        .filter(|q| !q.is_empty())
    {
        attempts += 1;
        match search_scoped(
            project_path.to_string(),
            candidate.to_owned(),
            Some(limit),
            scope.clone(),
        )
        .await
        {
            Ok(hits) if !hits.is_empty() => {
                return SearchOutcome {
                    hits,
                    attempts,
                    status: SearchStatus::Found,
                    query: query.clone(),
                    fallback_query: (candidate == fallback).then(|| fallback.clone()),
                    error: None,
                };
            }
            Ok(_) => {}
            Err(error) => last_error = Some(error),
        }
    }

    SearchOutcome {
        hits: Vec::new(),
        attempts,
        status: if last_error.is_some() {
            SearchStatus::Failed
        } else {
            SearchStatus::Empty
        },
        query,
        fallback_query: (!fallback.is_empty()).then_some(fallback),
        error: last_error,
    }
}

/// Substitutable retrieval boundary for a later runtime. Both automatic
/// lookups and explicit model calls pass through this interface.
pub(super) trait StoryRetriever {
    async fn retrieve(&self, query: &str, fallback: &str, limit: usize) -> SearchOutcome;
}

pub(super) struct WritingTools<'a> {
    pub project_path: &'a str,
    pub run: &'a WritingContext,
    pub pack: &'a Value,
}

impl StoryRetriever for WritingTools<'_> {
    async fn retrieve(&self, query: &str, fallback: &str, limit: usize) -> SearchOutcome {
        search_with_recovery(
            self.project_path,
            &self.run.scope,
            query,
            fallback,
            limit.clamp(1, 12),
        )
        .await
    }
}

#[derive(Debug)]
pub(super) struct ToolReply {
    pub text: String,
    pub success: bool,
    pub search: Option<SearchStatus>,
    pub action: Option<String>,
}

impl ToolReply {
    pub fn text(text: String) -> Self {
        Self {
            text,
            success: true,
            search: None,
            action: None,
        }
    }
    pub fn error(message: &str) -> Self {
        Self {
            text: json!({"error":message, "must_not_invent":true}).to_string(),
            success: false,
            search: None,
            action: None,
        }
    }
    fn data(value: Value) -> Self {
        if value.is_null() || value.as_array().is_some_and(Vec::is_empty) {
            return Self::error("在可读前文中没有找到相应记录，可换关键词补查。");
        }
        let raw = value.to_string();
        if raw.chars().count() > 12000 {
            return Self::text(
                json!({"truncated":true, "excerpt":raw.chars().take(12000).collect::<String>()})
                    .to_string(),
            );
        }
        Self::text(raw)
    }
    pub fn search(outcome: SearchOutcome) -> Self {
        let action = if let Some(hit) = outcome.hits.first() {
            format!(
                "正文检索命中 {} 条，首条见 {}/{} 第 {}–{} 行{}",
                outcome.hits.len(),
                hit["volume"].as_str().unwrap_or(""),
                hit["filename"].as_str().unwrap_or(""),
                hit["line_start"],
                hit["line_end"],
                if outcome.fallback_query.is_some() {
                    "（已换词补查）"
                } else {
                    ""
                }
            )
        } else {
            match outcome.status {
                SearchStatus::Failed => "正文检索失败，已标记证据缺口。",
                SearchStatus::InvalidQuery => "缺少检索词，已标记证据缺口。",
                _ => "可读前文中没有匹配原文，已标记证据缺口。",
            }
            .to_owned()
        };
        Self {
            text: outcome.as_tool_result(),
            success: outcome.is_evidence_ready(),
            search: Some(outcome.status),
            action: Some(action),
        }
    }
}

pub(super) const READING_TOOLS: &[&str] = &[
    "search_knowledge",
    "search_novel_text",
    "get_outline",
    "list_chapters",
    "read_chapter",
    "list_arc_summaries",
    "read_arc_summary",
    "get_character_profile",
    "get_character_state",
    "get_character_relationships",
    "get_character_knowledge",
    "get_active_plot_threads",
    "get_timeline",
    "get_story_state",
];

/// The caller controls which tools are offered during each round. This
/// dispatcher also rejects any tool without a chapter-scoped implementation.
impl WritingTools<'_> {
    pub async fn dispatch(&self, tool: &str, args: &Value, fallback: &str) -> ToolReply {
        let arg = |key: &str| args[key].as_str().unwrap_or("").trim();
        let name = arg("name");
        let scope = &self.run.scope;
        let memory = &self.run.memory;
        let confirmed = || memory.entries.iter().filter(|e| e.status == "confirmed");
        let summaries = &self.run.summaries;
        let value = match tool {
            "think_out_loud" if !arg("thought").is_empty() => return ToolReply::text("已记录。".into()),
            "prepare_chapter_context" => return ToolReply::text(self.pack.to_string()),
            "search_novel_text" => {
                let limit = args["limit"].as_u64().unwrap_or(4).min(12) as usize;
                return ToolReply::search(self.retrieve(arg("query"),fallback,limit).await);
            },
            "get_outline" => self.pack["outline_focus"].clone(),
            "list_chapters" => json!(scope.chapters),
            "read_chapter" => {
                let (volume, filename) = (arg("volume"), arg("filename"));
                if !scope.allows(volume, filename) {
                    return ToolReply::error("只能回读列表中明确早于本章的卷和文件。");
                }
                let path = std::path::Path::new(self.project_path).join("chapters").join(volume).join(filename);
                let Ok(Ok(text)) = tokio::task::spawn_blocking(move || std::fs::read_to_string(path)).await else {
                    return ToolReply::error("前文读取失败，请勿推断正文。");
                };
                let start = args["line_start"].as_u64().unwrap_or(1).clamp(1, u32::MAX as u64) as usize;
                let mut lines = text.lines().skip(start - 1).peekable();
                if lines.peek().is_none() { return ToolReply::error("请求行没有正文。"); }
                let mut content = String::new();
                let mut remaining = 10000;
                let mut end = start;
                let mut truncated = false;
                for (index, line) in lines.enumerate() {
                    if remaining == 0 { truncated = true; break; }
                    let count = line.chars().count();
                    content.extend(line.chars().take(remaining));
                    end = start + index;
                    if count > remaining { truncated = true; break; }
                    content.push('\n');
                    remaining = remaining.saturating_sub(count + 1);
                }
                json!({"volume":volume,"filename":filename,"line_start":start,"line_end":end,
                    "truncated":truncated,"content":content})
            },
            "list_arc_summaries" => json!(summaries.iter().map(|s| json!({
                "id":s.id,"title":s.title,"volume":s.volume,"start":s.start_chapter,"end":s.end_chapter
            })).collect::<Vec<_>>()),
            "read_arc_summary" => json!(summaries.iter().find(|s| s.id == arg("summary_id"))),
            "search_knowledge" if !arg("query").is_empty() => {
                let category = arg("category");
                let mut results = search_entries(confirmed().cloned().collect(),arg("query"),
                    (!category.is_empty()).then_some(category));
                results.truncate(12);
                json!(results)
            },
            "get_character_profile" if !name.is_empty() => {
                json!(confirmed().find(|e| e.category == "character" && e.name == name)
                    .map(|profile| json!({"profile":profile, "latest_state":memory.latest_state(name)})))
            },
            "get_character_knowledge" if !name.is_empty() => json!(memory.character_knowledge(name)),
            "get_character_state" if !name.is_empty() => {
                let chapter = arg("chapter");
                if chapter.is_empty() { json!(memory.latest_state(name)) } else {
                    let Some(rank) = scope.chapter_rank(chapter) else {
                        return ToolReply::error("指定章节不在可读前文内或定位不明确。");
                    };
                    json!(memory.states.iter().rev().find(|s| s.character_name == name && scope.chapter_rank(&s.chapter_ref) == Some(rank)))
                }
            },
            "get_character_relationships" if !name.is_empty() => json!(confirmed().filter(|e| {
                e.category == "relationship" && ["source_character","target_character"].iter()
                    .any(|key| e.attributes.get(*key).and_then(Value::as_str) == Some(name))
            }).collect::<Vec<_>>()),
            "get_active_plot_threads" => {
                let status = arg("status_filter");
                json!(confirmed().filter(|e| e.category == "plot_thread" && if status.is_empty() {
                    is_active_thread(e)
                } else { e.attributes.get("status").and_then(Value::as_str) == Some(status) }).collect::<Vec<_>>())
            },
            "get_timeline" => {
                let timeline = match arg("timeline_name") { "" => "主线时间轴", n => n };
                let Some(entry) = confirmed().find(|e| e.category == "timeline" && e.name == timeline) else {
                    return ToolReply::error("未找到该时间轴。");
                };
                if let Some(events) = entry.attributes.get("events").and_then(Value::as_array) {
                    let last = args["last_n"].as_u64().filter(|n| *n>0).unwrap_or(events.len() as u64);
                    json!(&events[events.len().saturating_sub(last as usize)..])
                } else { json!(entry) }
            },
            "get_story_state" => {
                let category = arg("category");
                let entity = arg("name");
                let query = arg("query");
                memory.dynamic_state(
                    (!category.is_empty()).then_some(category),
                    (!entity.is_empty()).then_some(entity),
                    (!query.is_empty()).then_some(query),
                    args["last_n"].as_u64().unwrap_or(20).clamp(1, 40) as usize,
                )
            },
            _ => return ToolReply::error("写作工具不可用或缺少必要参数。"),
        };
        ToolReply::data(value)
    }
}
