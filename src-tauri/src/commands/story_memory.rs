//! Read-only chapter projection of the author's knowledge base. Never persist a
//! projected entry: a later chapter may still need the omitted history.
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{json, Value};

use super::character_state::{read_all_character_states, CharacterStateSnapshot};
use super::knowledge::{
    clear_identity_review, flag_character_identity_conflicts, normalize_knowledge_attributes,
    normalize_plot_thread_status, read_all_knowledge_entries, KnowledgeEntryData,
};
use super::state_delta::{restore_entry_from_latest_delta, synced_chapters};
use super::story_scope::StoryScope;
use super::summaries::stable_summary_hash;

pub struct StoryMemory {
    pub entries: Vec<KnowledgeEntryData>,
    pub states: Vec<CharacterStateSnapshot>,
    stale: HashSet<String>,
}

impl StoryMemory {
    pub fn load(project_path: &str, scope: &StoryScope) -> Self {
        let mut stale = HashSet::new();
        let mut stale_ranks = HashSet::new();
        for record in synced_chapters(project_path) {
            let reference = &record.chapter_ref;
            let Some(rank) = scope.chapter_rank(reference) else {
                // An unknown reference is excluded below even when the
                // editor has not yet identified the current chapter.
                continue;
            };
            let chapter = rank.checked_sub(1).and_then(|i| scope.chapters.get(i));
            let hash = chapter.and_then(|chapter| {
                let (volume, filename) = (&chapter.volume, &chapter.filename);
                let path = Path::new(project_path)
                    .join("chapters")
                    .join(volume)
                    .join(filename);
                std::fs::read_to_string(path)
                    .ok()
                    .map(|text| stable_summary_hash(&text))
            });
            if hash.as_ref() != Some(&record.content_hash) {
                stale_ranks.insert(rank);
                stale.insert(reference.clone());
                if let Some(chapter) = chapter {
                    let (volume, filename) = (&chapter.volume, &chapter.filename);
                    stale.insert(format!("{volume}/{filename}"));
                }
            }
        }

        let visible = |reference: &str| {
            scope
                .chapter_rank(reference)
                .is_some_and(|rank| !stale_ranks.contains(&rank))
        };
        let mut states = read_all_character_states(project_path);
        states.retain(|state| visible(&state.chapter_ref));
        states.sort_by_cached_key(|state| {
            (
                scope.chapter_rank(&state.chapter_ref),
                state.created_at.clone(),
            )
        });
        let mut entries: Vec<_> = read_all_knowledge_entries(project_path)
            .into_iter()
            .filter(|_| scope.is_bound())
            .filter_map(|entry| project_entry(entry, scope, &visible))
            .collect();
        flag_character_identity_conflicts(&mut entries);
        inherit_partial_states(&mut states, &entries);
        Self {
            entries,
            states,
            stale,
        }
    }

    pub fn is_stale(&self, reference: &str) -> bool {
        self.stale.contains(reference)
    }

    pub fn latest_state(&self, name: &str) -> Option<&CharacterStateSnapshot> {
        self.states
            .iter()
            .rev()
            .find(|state| state.character_name == name)
    }

    /// A character appearing in an event is not proof of their knowing it.
    /// Only explicit disclosures and that character's own snapshots count.
    pub fn character_knowledge(&self, name: &str) -> Vec<Value> {
        let mut facts = Vec::new();
        let mut seen = HashSet::new();
        let mut add = |fact: &str, source: &Value| {
            if !fact.trim().is_empty() && seen.insert(fact.trim().to_string()) {
                facts.push(json!({
                    "fact": fact,
                    "source_ref": reference_of(source),
                    "evidence": source["evidence"],
                    "volume": source["volume"],
                    "filename": source["filename"],
                    "line_start": source["line_start"],
                    "line_end": source["line_end"],
                }));
            }
        };
        let knows = |value: &Value| {
            value
                .as_array()
                .is_some_and(|people| people.iter().any(|person| person.as_str() == Some(name)))
        };
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.status == "confirmed")
        {
            let history = entry
                .attributes
                .get("state_delta_history")
                .and_then(Value::as_array);
            for change in history.into_iter().flatten() {
                if knows(&change["known_by"]) {
                    if let Some(summary) = change["summary"].as_str() {
                        add(summary, change);
                    }
                }
            }
            if entry.attributes.get("known_by").is_some_and(knows) {
                let fact = base_description(entry);
                let source = entry
                    .source_refs
                    .first()
                    .cloned()
                    .unwrap_or_else(|| json!({"chapter":entry.first_appearance}));
                add(&fact, &source);
            }
        }
        for state in self
            .states
            .iter()
            .rev()
            .filter(|state| state.character_name == name)
        {
            for fact in &state.snapshot.secrets_known {
                add(fact, &json!({"chapter": state.chapter_ref}));
            }
        }
        facts
    }
}

/// Confirmed changes only record changed fields. Rebuild the prior location
/// and goals at read time, after filtering out stale and future snapshots.
/// Manually authored snapshots remain authoritative, including empty fields.
fn inherit_partial_states(states: &mut [CharacterStateSnapshot], entries: &[KnowledgeEntryData]) {
    let mut changes = HashSet::new();
    for entry in entries
        .iter()
        .filter(|e| e.category == "character" && e.status == "confirmed")
    {
        if let Some(history) = entry
            .attributes
            .get("state_delta_history")
            .and_then(Value::as_array)
        {
            for item in history {
                changes.insert((entry.id.as_str(), reference_of(item)));
            }
        }
    }
    let mut previous = HashMap::new();
    for state in states {
        let snapshot = &mut state.snapshot;
        if changes.contains(&(state.character_id.as_str(), state.chapter_ref.as_str())) {
            if let Some((location, goals)) = previous.get(&state.character_id) {
                if snapshot.location.is_empty() {
                    snapshot.location.clone_from(location);
                }
                if snapshot.current_goals.is_empty() {
                    snapshot.current_goals.clone_from(goals);
                }
            }
        }
        previous.insert(
            state.character_id.clone(),
            (snapshot.location.clone(), snapshot.current_goals.clone()),
        );
    }
}

pub fn is_active_thread(entry: &KnowledgeEntryData) -> bool {
    entry.category == "plot_thread"
        && entry.status == "confirmed"
        && !matches!(
            entry
                .attributes
                .get("status")
                .and_then(Value::as_str)
                .and_then(normalize_plot_thread_status),
            Some("resolved" | "abandoned")
        )
}

fn reference_of(source: &Value) -> &str {
    ["chapter", "chapter_ref", "source_chapter"]
        .iter()
        .find_map(|key| {
            source
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| source.as_str())
        .unwrap_or("")
}

fn base_description(entry: &KnowledgeEntryData) -> String {
    if entry.attributes.get("created_by").and_then(Value::as_str)
        == Some("state_delta_confirmation")
    {
        return String::new();
    }
    let mut base = entry.description.clone();
    if let Some(history) = entry
        .attributes
        .get("state_delta_history")
        .and_then(Value::as_array)
    {
        for change in history {
            if let Some(summary) = change["summary"].as_str() {
                base = base.replace(&format!("；{}：{summary}", reference_of(change)), "");
                if base == summary {
                    base.clear();
                }
            }
        }
    }
    base
}

fn project_entry(
    mut entry: KnowledgeEntryData,
    scope: &StoryScope,
    visible: &impl Fn(&str) -> bool,
) -> Option<KnowledgeEntryData> {
    clear_identity_review(&mut entry);
    let base = base_description(&entry);
    let has_history = entry
        .attributes
        .get("state_delta_history")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    let first_visible =
        entry.first_appearance.trim().is_empty() || visible(&entry.first_appearance);
    let mut omitted = !first_visible;
    let mut has_visible_source = false;
    let mut keep = |item: &Value| {
        let reference = reference_of(item);
        if reference.is_empty() || reference == "未标注来源" {
            return true;
        }
        let keep = visible(reference);
        omitted |= !keep;
        has_visible_source |= keep;
        keep
    };
    entry.source_refs.retain(&mut keep);
    entry
        .source_refs
        .sort_by_cached_key(|source| scope.chapter_rank(reference_of(source)));
    for key in [
        "state_delta_history",
        "status_history",
        "events",
        "clues",
        "evolution",
    ] {
        if let Some(items) = entry.attributes.get_mut(key).and_then(Value::as_array_mut) {
            items.retain(&mut keep);
            items.sort_by_cached_key(|item| scope.chapter_rank(reference_of(item)));
            if key == "events" {
                // Normalization sorts by event_order. Project a local sequence
                // so late confirmation of an earlier chapter can't reverse it.
                for (i, item) in items.iter_mut().enumerate().filter(|(_, v)| v.is_object()) {
                    item["event_order"] = json!(i + 1);
                }
            }
        }
    }
    if omitted && !has_visible_source {
        return None;
    }
    if omitted {
        // Derived text and free-form overlays may contain later events. Only
        // reconstruct from sources known to be in the writing window.
        entry.related_entries.clear();
        entry.last_updated.clear();
        if let Some(items) = entry
            .attributes
            .get_mut("status_history")
            .and_then(Value::as_array_mut)
        {
            items.retain(|item| item["reason"] != "normalized_current_status");
        }
        entry.attributes.retain(|key, _| {
            matches!(
                key.as_str(),
                "state_delta_history"
                    | "status_history"
                    | "events"
                    | "clues"
                    | "evolution"
                    | "source_character"
                    | "target_character"
                    | "created_by"
                    | "fact_status"
            )
        });
        entry.description.clear();
        if !first_visible {
            entry.first_appearance = entry
                .source_refs
                .first()
                .map(reference_of)
                .unwrap_or_default()
                .to_owned();
        }
    }
    if has_history {
        restore_entry_from_latest_delta(&mut entry);
        if entry.attributes.get("created_by").and_then(Value::as_str)
            == Some("state_delta_confirmation")
        {
            if let Some(source) = entry.source_refs.first() {
                entry.first_appearance = reference_of(source).to_owned();
            }
        }
        // Keep base facts distinguishable from later disclosures. An entry's
        // original known_by must never apply to every subsequent change.
        if !base.is_empty() && !omitted {
            entry.description = base;
        } else {
            entry.attributes.remove("known_by");
            entry.description.clear();
        }
        let history = entry
            .attributes
            .get("state_delta_history")
            .and_then(Value::as_array)?;
        for item in history {
            if let Some(summary) = item["summary"].as_str() {
                if !entry.description.is_empty() {
                    entry
                        .description
                        .push_str(&format!("；{}：", reference_of(item)));
                }
                entry.description.push_str(summary);
            }
        }
        if let Some(confidence) = history.last().and_then(|item| item["confidence"].as_f64()) {
            entry.confidence = confidence as f32;
        }
    }
    if omitted && entry.description.is_empty() {
        entry.description = entry
            .source_refs
            .iter()
            .filter_map(|source| source["evidence"].as_str())
            .collect::<Vec<_>>()
            .join("；");
    }
    if entry.category == "plot_thread" {
        // A note saved out of order used to copy the book's last status into
        // the clue. Discard that derived value, including in older projects.
        if let Some(items) = entry
            .attributes
            .get_mut("status_history")
            .and_then(Value::as_array_mut)
        {
            items.retain(|item| item["change_type"] != "updated");
        }
        if let Some(status) = thread_status(&entry, scope) {
            entry.attributes.insert("status".into(), json!(status));
        }
    }
    entry
        .attributes
        .insert("source_refs".into(), json!(entry.source_refs));
    normalize_knowledge_attributes(&entry.category, &entry.name, &mut entry.attributes);
    Some(entry)
}

fn thread_status(entry: &KnowledgeEntryData, scope: &StoryScope) -> Option<&'static str> {
    // For a tie, prefer an explicit recorded transition over a generic
    // "updated" change. A note about a closed thread doesn't reopen it.
    ["state_delta_history", "clues", "status_history"]
        .iter()
        .filter_map(|key| entry.attributes.get(*key).and_then(Value::as_array))
        .flatten()
        .filter(|item| {
            item["reason"] != "normalized_current_status"
                && item["change_type"] != "updated"
                && item["type"] != "updated"
        })
        .filter_map(|item| {
            let position = scope.chapter_rank(reference_of(item))?;
            let status = ["status", "status_after", "change_type", "type"]
                .iter()
                .find_map(|key| item[*key].as_str().and_then(normalize_plot_thread_status))?;
            Some((position, status))
        })
        .max_by_key(|(position, _)| *position)
        .map(|(_, status)| status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{
        agent_context::ChapterContextRequest, knowledge::write_knowledge_entries,
        state_delta::apply_state_delta, story_scope::writing_scope,
    };
    use std::{fs, path::PathBuf};

    struct Book(PathBuf);

    impl Book {
        fn new() -> Self {
            let book =
                Self(std::env::temp_dir().join(format!("story-memory-{}", uuid::Uuid::new_v4())));
            fs::create_dir_all(book.0.join("chapters/卷一")).unwrap();
            for index in 1..=5 {
                book.set_chapter(index, "林照抵达水闸。\n沈清看见铜印。");
            }
            book
        }

        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }

        fn set_chapter(&self, n: usize, content: &str) {
            fs::write(
                self.0.join(format!("chapters/卷一/{n:03}.md")),
                format!("# 第{n}章\n\n{content}\n"),
            )
            .unwrap();
        }

        fn memory(&self, n: usize) -> StoryMemory {
            let scope = writing_scope(
                self.path(),
                &ChapterContextRequest {
                    volume_title: Some("卷一".into()),
                    chapter_title: Some(format!("第{n}章")),
                    chapter_index: Some(n),
                    chapter_filename: Some(format!("{n:03}.md")),
                    ..Default::default()
                },
            );
            StoryMemory::load(self.path(), &scope)
        }

        fn report(&self, n: usize, candidates: Vec<Value>) -> String {
            let content =
                fs::read_to_string(self.0.join(format!("chapters/卷一/{n:03}.md"))).unwrap();
            json!({
                "version":1, "chapter_ref": format!("卷一 - 第{n}章"),
                "content_hash":stable_summary_hash(&content), "valid_count": candidates.len(),
                "candidates": candidates, "warnings": [], "blocked_count":0,
                "warning_count":0, "raw_model_text":""
            })
            .to_string()
        }

        async fn confirm(&self, n: usize, candidates: Vec<Value>) {
            let selected = (0..candidates.len()).collect();
            let result =
                apply_state_delta(self.path().into(), self.report(n, candidates), selected)
                    .await
                    .unwrap();
            assert!(result.success, "{:?}", result.error);
        }
    }

    impl Drop for Book {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn thread(change: &str, fact: &str, people: &[&str]) -> Value {
        json!({"category":"plot_thread", "name":"铜印之谜", "change_type":change,
            "summary":fact, "evidence":"沈清看见铜印。", "confidence":1.0, "known_by":people})
    }

    #[tokio::test]
    async fn reconstructs_disclosures_and_thread_status_at_the_writing_chapter() {
        let book = Book::new();
        book.confirm(
            1,
            vec![
                thread("planted", "铜印还在", &["沈清"]),
                json!({"category":"character","name":"林照","change_type":"moved","after":"水闸",
                "summary":"林照到了水闸","evidence":"林照抵达水闸。"}),
            ],
        )
        .await;
        book.confirm(
            2,
            vec![
                thread("advanced", "铜印带血", &["林照"]),
                json!({"category":"character","name":"林照","change_type":"revealed",
                "summary":"林照身世之谜","evidence":"沈清看见铜印。","known_by":["沈清"]}),
            ],
        )
        .await;
        book.confirm(3, vec![thread("resolved", "幕后主使现身", &["林照"])])
            .await;
        book.confirm(4, vec![thread("updated", "补记结局", &[])])
            .await;

        assert!(book.memory(1).entries.is_empty());
        let early = book.memory(2);
        let entry = early.entries.iter().find(|e| is_active_thread(e)).unwrap();
        assert_eq!(entry.attributes["status"], "planted");
        let projected = serde_json::to_string(&early.entries).unwrap();
        for later in ["幕后主使", "铜印带血", "林照身世", "补记结局", "resolved"] {
            assert!(!projected.contains(later), "{later} in {projected}");
        }
        assert!(early.character_knowledge("林照").is_empty());
        assert!(early.character_knowledge("沈青").is_empty());
        let facts = early.character_knowledge("沈清");
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0]["line_start"], 4);
        assert_eq!(facts[0]["filename"], "001.md");

        let middle = book.memory(3);
        assert_eq!(
            middle.latest_state("林照").unwrap().snapshot.location,
            "水闸"
        );
        assert_eq!(middle.character_knowledge("林照").len(), 1);
        assert_eq!(middle.character_knowledge("沈清").len(), 2);
        assert!(middle.entries.iter().any(is_active_thread));
        assert!(!book.memory(4).entries.iter().any(is_active_thread));
        let late = book.memory(5);
        assert!(!late.entries.iter().any(is_active_thread));
        assert_eq!(
            late.entries
                .iter()
                .find(|e| e.category == "plot_thread")
                .unwrap()
                .attributes["status"],
            "resolved"
        );
    }

    #[test]
    fn future_aliases_cannot_trigger_or_describe_an_earlier_identity_conflict() {
        let book = Book::new();
        let character = |name: &str, n: usize| {
            serde_json::from_value::<KnowledgeEntryData>(json!({
            "id":name,"category":"character","name":name,"description":"守门人",
            "first_appearance":format!("卷一 - 第{n}章"),"attributes":{"aliases":["黑衣人","城主"]}
        })).unwrap()
        };
        write_knowledge_entries(book.path(), &[character("林照", 1), character("唐远", 3)])
            .unwrap();
        let early = book.memory(2);
        assert_eq!(early.entries.len(), 1);
        assert_eq!(early.entries[0].status, "confirmed");
        assert!(!serde_json::to_string(&early.entries)
            .unwrap()
            .contains("唐远"));
        let late = book.memory(4);
        assert!(late.entries.iter().all(|e| e.status == "conflicted"));
        assert_eq!(json!(late.entries), json!(book.memory(4).entries));
    }

    #[tokio::test]
    async fn an_earlier_note_cannot_import_a_future_resolution() {
        let book = Book::new();
        book.confirm(1, vec![thread("planted", "铜印还在", &[])])
            .await;
        book.confirm(4, vec![thread("resolved", "幕后主使现身", &[])])
            .await;
        book.confirm(2, vec![thread("updated", "补记铜印的纹饰", &[])])
            .await;
        let earlier = book.memory(3);
        let entry = earlier
            .entries
            .iter()
            .find(|e| is_active_thread(e))
            .unwrap();
        assert_eq!(entry.attributes["status"], "planted");
        assert!(!serde_json::to_string(&earlier.entries)
            .unwrap()
            .contains("resolved"));
        assert!(!book.memory(5).entries.iter().any(is_active_thread));
    }

    #[tokio::test]
    async fn rewrite_supersedes_old_deltas_and_rejects_unsaved_or_outdated_reports() {
        let book = Book::new();
        let first = thread("planted", "旧线索", &["沈清"]);
        let report = book.report(1, vec![first.clone()]);
        book.confirm(
            1,
            vec![
                first,
                json!({"category":"character", "name":"林照", "change_type":"moved",
                "after":"水闸", "summary":"林照抵达水闸。", "evidence":"林照抵达水闸。"}),
            ],
        )
        .await;
        book.set_chapter(1, "林照抵达东门。\n沈清看见铜印。");
        assert!(apply_state_delta(book.path().into(), report, vec![0])
            .await
            .is_err());
        let edited = book.memory(2);
        assert!(edited.is_stale("卷一/001.md"));
        assert!(edited.entries.is_empty() && edited.states.is_empty());
        book.confirm(1, vec![thread("invalidated", "新的替代说法", &["林照"])])
            .await;
        let after = book.memory(2);
        assert!(after.states.is_empty());
        assert!(after.character_knowledge("沈清").is_empty());
        assert_eq!(after.character_knowledge("林照")[0]["fact"], "新的替代说法");
        assert_eq!(after.entries.len(), 1);
        assert!(!is_active_thread(&after.entries[0]));
        assert!(!serde_json::to_string(&after.entries)
            .unwrap()
            .contains("旧线索"));
    }

    #[tokio::test]
    async fn confirming_in_batches_and_retrying_preserves_identity_and_snapshot_fields() {
        let book = Book::new();
        let movement = json!({"category":"character","name":"林照","change_type":"moved","after":"水闸",
            "summary":"林照到了水闸","evidence":"林照抵达水闸。"});
        book.confirm(1, vec![movement.clone()]).await;
        let id = book.memory(2).entries[0].id.clone();
        let changes = vec![
            movement,
            json!({"category":"character","name":"林照","change_type":"updated",
                "summary":"守住水闸","evidence":"林照抵达水闸。"}),
            json!({"category":"character","name":"林照","change_type":"revealed",
                "summary":"铜印还在","after":"铜印还在","evidence":"沈清看见铜印。","known_by":["林照"]}),
        ];
        book.confirm(1, changes.clone()).await;
        book.confirm(1, changes).await;
        let memory = book.memory(2);
        assert_eq!(memory.entries.len(), 1);
        assert_eq!(memory.entries[0].id, id);
        assert_eq!(memory.entries[0].source_refs.len(), 3);
        assert_eq!(memory.states.len(), 1);
        let snapshot = &memory.states[0].snapshot;
        assert_eq!(snapshot.location, "水闸");
        assert_eq!(snapshot.current_goals, ["守住水闸"]);
        assert_eq!(snapshot.secrets_known, ["铜印还在"]);
        assert_eq!(synced_chapters(book.path())[0].applied_count, 3);
        let summaries = crate::commands::summaries::read_summary_store(book.path()).summaries;
        assert_eq!(summaries.len(), 1);
        for fact in ["林照到了水闸", "守住水闸", "铜印还在"] {
            assert_eq!(summaries[0].content.matches(fact).count(), 1);
        }
    }

    #[tokio::test]
    async fn backfilled_chapters_keep_story_order_and_rebuild_only_valid_partial_states() {
        let book = Book::new();
        let event = |label: &str| {
            json!({"category":"timeline", "name":label, "summary":label,
            "change_type":"created", "evidence":"林照抵达水闸。"})
        };
        book.confirm(
            3,
            vec![
                event("后发生"),
                json!({"category":"character","name":"林照","change_type":"updated",
                "summary":"守闸到天亮","evidence":"林照抵达水闸。"}),
            ],
        )
        .await;
        book.confirm(
            1,
            vec![
                event("先发生"),
                json!({"category":"character","name":"林照","change_type":"moved","after":"水闸",
                "summary":"林照到了水闸","evidence":"林照抵达水闸。"}),
            ],
        )
        .await;
        let memory = book.memory(4);
        let timeline = memory
            .entries
            .iter()
            .find(|e| e.category == "timeline")
            .unwrap();
        assert_eq!(timeline.first_appearance, "卷一 - 第1章");
        assert_eq!(timeline.attributes["events"][0]["name"], "先发生");
        assert_eq!(timeline.attributes["events"][1]["name"], "后发生");
        let latest = memory.latest_state("林照").unwrap();
        assert_eq!(latest.chapter_ref, "卷一 - 第3章");
        assert_eq!(latest.snapshot.location, "水闸");
        assert_eq!(latest.snapshot.current_goals, ["守闸到天亮"]);
        book.set_chapter(1, "林照前往东门。");
        let stale = book.memory(4);
        assert!(stale
            .latest_state("林照")
            .unwrap()
            .snapshot
            .location
            .is_empty());
        assert!(!serde_json::to_string(&stale.entries)
            .unwrap()
            .contains("先发生"));
    }

    #[tokio::test]
    async fn editor_filename_works_without_markdown_heading() {
        let book = Book::new();
        let body = "沈清看见铜印。\n";
        fs::write(book.0.join("chapters/卷一/第1章.md"), body).unwrap();
        fs::remove_file(book.0.join("chapters/卷一/001.md")).unwrap();
        let report = json!({
            "version":1, "chapter_ref":"卷一 - 第1章", "content_hash":stable_summary_hash(body),
            "valid_count":1, "candidates":[thread("planted", "铜印", &["沈清"])],
            "warnings":[], "blocked_count":0, "warning_count":0, "raw_model_text":""
        });
        let applied = apply_state_delta(book.path().into(), report.to_string(), vec![0])
            .await
            .unwrap();
        assert!(applied.success);
        let facts = book.memory(2).character_knowledge("沈清");
        assert_eq!(facts[0]["filename"], "第1章.md");
        assert_eq!(facts[0]["line_start"], 1);
    }

    #[tokio::test]
    async fn original_known_by_never_grants_later_disclosures() {
        let book = Book::new();
        let entry = serde_json::from_value(json!({
            "id":"seal", "category":"plot_thread", "name":"铜印之谜", "description":"铜印来自皇宫",
            "first_appearance":"卷一 - 第1章", "attributes":{"known_by":["林照"]}
        }))
        .unwrap();
        write_knowledge_entries(book.path(), &[entry]).unwrap();
        book.confirm(2, vec![thread("advanced", "铜印已经调包", &["沈清"])])
            .await;
        let after = book.memory(3);
        assert_eq!(after.character_knowledge("林照")[0]["fact"], "铜印来自皇宫");
        assert_eq!(after.character_knowledge("沈清")[0]["fact"], "铜印已经调包");
    }
}
