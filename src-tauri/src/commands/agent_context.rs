use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;

use super::chapter::{list_chapters, read_chapter};
use super::character_state::get_latest_character_state;
use super::knowledge::read_all_knowledge_entries;
use super::outline::OutlineData;
use super::summaries::read_summary_store;

/// 写作上下文包请求。字段来自前端章节定位，也可以由模型工具调用时显式传入。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChapterContextRequest {
    pub volume_title: Option<String>,
    pub chapter_title: Option<String>,
    pub chapter_index: Option<usize>,
    pub involved_characters: Vec<String>,
    pub max_previous_chapters: usize,
    pub include_summaries: bool,
    pub long_context: bool,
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
            chapter_title: read_optional_string(args, "chapter_title"),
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
        }
    }

    /// 用后端已知的当前章节信息补齐模型工具参数，避免模型漏填导致上下文包失效。
    pub fn merge_defaults(mut self, defaults: &ChapterContextRequest) -> Self {
        if self.volume_title.as_deref().unwrap_or("").trim().is_empty() {
            self.volume_title = defaults.volume_title.clone();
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
        self
    }

    /// 转成工具调用参数 JSON，供后端降级模式或强制工具阶段复用。
    pub fn to_tool_args(&self) -> serde_json::Value {
        json!({
            "volume_title": self.volume_title.clone().unwrap_or_default(),
            "chapter_title": self.chapter_title.clone().unwrap_or_default(),
            "chapter_index": self.chapter_index.unwrap_or(0),
            "involved_characters": self.involved_characters,
            "max_previous_chapters": self.max_previous_chapters.max(1),
            "include_summaries": self.include_summaries,
            "long_context": self.long_context,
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

fn load_outline_data(project_path: &str) -> Option<OutlineData> {
    let path = Path::new(project_path).join("outline.yaml");
    let content = std::fs::read_to_string(path).ok()?;
    serde_yaml::from_str::<OutlineData>(&content).ok()
}

fn compact_outline_focus(
    outline: &OutlineData,
    volume_title: Option<&str>,
    chapter_title: Option<&str>,
) -> serde_json::Value {
    let matched_volume = volume_title.and_then(|title| {
        outline.volumes.iter().find(|volume| {
            volume.title == title
                || sanitize_fs_name(&volume.title) == title
                || title.contains(&volume.title)
                || volume.title.contains(title)
        })
    });

    if let Some(volume) = matched_volume {
        let current_idx = chapter_title.and_then(|title| {
            volume
                .children
                .iter()
                .position(|chapter| chapter.title == title || title.contains(&chapter.title))
        });
        let nearby = current_idx
            .map(|idx| {
                let start = idx.saturating_sub(2);
                let end = (idx + 3).min(volume.children.len());
                volume.children[start..end]
                    .iter()
                    .map(|chapter| {
                        json!({
                            "title": chapter.title,
                            "summary": chapter.summary,
                            "status": chapter.status,
                            "key_events": chapter.key_events,
                            "characters_involved": chapter.characters_involved,
                            "is_current": chapter_title
                                .map(|title| chapter.title == title)
                                .unwrap_or(false),
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_else(|| {
                volume
                    .children
                    .iter()
                    .take(8)
                    .map(|chapter| {
                        json!({
                            "title": chapter.title,
                            "summary": chapter.summary,
                            "status": chapter.status,
                            "key_events": chapter.key_events,
                            "characters_involved": chapter.characters_involved,
                        })
                    })
                    .collect::<Vec<_>>()
            });

        json!({
            "book_title": outline.title,
            "volume": {
                "title": volume.title,
                "summary": volume.summary,
                "key_events": volume.key_events,
            },
            "nearby_chapters": nearby,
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

/// 构建确定性的写作上下文包，减少模型自行摸索工具造成的漏读、乱读和上下文膨胀。
pub async fn prepare_chapter_context(project_path: &str, request: ChapterContextRequest) -> String {
    let volume_title = request.volume_title.as_deref().unwrap_or("");
    let volume_folder = sanitize_fs_name(volume_title);
    let chapter_title = request.chapter_title.as_deref().unwrap_or("");
    let max_previous = if request.long_context {
        request.max_previous_chapters.clamp(1, 20)
    } else {
        request.max_previous_chapters.clamp(1, 4)
    };
    let previous_tail_chars = if request.long_context { 20000 } else { 5000 };
    let summary_chars = if request.long_context { 8000 } else { 3000 };
    let character_desc_chars = if request.long_context { 3000 } else { 1200 };
    let plot_thread_chars = if request.long_context { 3000 } else { 1200 };
    let summary_limit = if request.long_context { 20 } else { 6 };
    let character_limit = if request.long_context { 30 } else { 12 };
    let plot_thread_limit = if request.long_context { 40 } else { 12 };
    let timeline_limit = if request.long_context { 10 } else { 3 };

    let outline_focus = load_outline_data(project_path)
        .map(|outline| {
            compact_outline_focus(
                &outline,
                request.volume_title.as_deref(),
                request.chapter_title.as_deref(),
            )
        })
        .unwrap_or_else(|| json!({"warning": "未找到或无法解析 outline.yaml"}));

    let chapters = list_chapters(project_path.to_string())
        .await
        .unwrap_or_default();
    let same_volume: Vec<_> = chapters
        .into_iter()
        .filter(|chapter| {
            chapter.volume == volume_folder
                || chapter.volume == volume_title
                || chapter.volume.contains(volume_title)
                || volume_title.contains(&chapter.volume)
        })
        .collect();

    let current_pos = same_volume
        .iter()
        .position(|chapter| {
            chapter.title == chapter_title
                || chapter.filename.trim_end_matches(".md") == chapter_title
                || chapter_title.contains(&chapter.title)
        })
        .or_else(|| request.chapter_index.and_then(|idx| idx.checked_sub(1)))
        .unwrap_or(same_volume.len());

    let start = current_pos.saturating_sub(max_previous);
    let previous_chapters = same_volume
        .iter()
        .skip(start)
        .take(current_pos.saturating_sub(start))
        .map(|chapter| async {
            let content = read_chapter(
                project_path.to_string(),
                chapter.volume.clone(),
                chapter.filename.clone(),
            )
            .await
            .ok()
            .and_then(|res| res.data)
            .unwrap_or_default();

            json!({
                "volume": chapter.volume,
                "filename": chapter.filename,
                "title": chapter.title,
                "tail_excerpt": tail_excerpt(&content, previous_tail_chars),
            })
        });

    let mut previous = Vec::new();
    for item in previous_chapters {
        previous.push(item.await);
    }

    let summaries = if request.include_summaries {
        let store = read_summary_store(project_path);
        let mut matched = store
            .summaries
            .into_iter()
            .filter(|summary| {
                summary.volume == volume_title
                    || summary.volume == volume_folder
                    || summary.volume.contains(volume_title)
                    || volume_title.contains(&summary.volume)
            })
            .collect::<Vec<_>>();
        matched.sort_by(|a, b| b.tier.cmp(&a.tier).then(b.created_at.cmp(&a.created_at)));
        matched
            .into_iter()
            .take(summary_limit)
            .map(|summary| {
                json!({
                    "id": summary.id,
                    "tier": summary.tier,
                    "title": summary.title,
                    "range": [summary.start_chapter, summary.end_chapter],
                    "content": truncate_middle(&summary.content, summary_chars),
                })
            })
            .collect::<Vec<_>>()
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
    let mut characters = Vec::new();
    for name in character_names.iter().take(character_limit) {
        let profile = all_entries
            .iter()
            .find(|entry| entry.category == "character" && entry.name == *name)
            .map(|entry| {
                json!({
                    "name": entry.name,
                    "description": truncate_middle(&entry.description, character_desc_chars),
                    "attributes": entry.attributes,
                    "first_appearance": entry.first_appearance,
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

    let active_plot_threads = all_entries
        .iter()
        .filter(|entry| entry.category == "plot_thread")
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
            })
        })
        .collect::<Vec<_>>();

    let timelines = all_entries
        .iter()
        .filter(|entry| entry.category == "timeline")
        .take(timeline_limit)
        .map(|entry| {
            json!({
                "name": entry.name,
                "description": truncate_middle(&entry.description, 800),
                "attributes": entry.attributes,
            })
        })
        .collect::<Vec<_>>();

    let context = json!({
        "context_pack_version": 1,
        "long_context": request.long_context,
        "current_chapter": {
            "volume_title": request.volume_title,
            "volume_folder": volume_folder,
            "chapter_title": request.chapter_title,
            "chapter_index": request.chapter_index,
        },
        "outline_focus": outline_focus,
        "previous_chapters": previous,
        "tiered_summaries": summaries,
        "characters": characters,
        "active_plot_threads": active_plot_threads,
        "timelines": timelines,
        "usage_instruction": "写作前请优先依据 previous_chapters 的末尾片段完成开头衔接；角色外貌、说话风格、关系和伏笔必须以本上下文包为准。若缺少信息，再调用更细粒度工具补查。",
    });

    serde_json::to_string_pretty(&context).unwrap_or_else(|_| "{}".to_string())
}
