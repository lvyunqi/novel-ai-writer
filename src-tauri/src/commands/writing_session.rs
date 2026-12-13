//! Bounded research for one chapter. A checkpoint holds source coordinates,
//! never model messages, generated prose, reasoning, or request parameters.
use super::story_scope::StoryScope;
use super::summaries::stable_summary_hash;
use super::writing_tools::{SearchStatus, ToolReply};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const MAX_SOURCES: usize = 12;
const MAX_EXCERPT: usize = 700;
const MAX_CHECKPOINT_BYTES: u64 = 64 * 1024;

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
struct Source {
    volume: String,
    filename: String,
    line_start: usize,
    line_end: usize,
    source_hash: String,
    // Several overlapping search hits can come from the same long line.
    offset: usize,
    bytes: usize,
}

impl Source {
    fn reference(&self) -> String {
        format!("{}/{}", self.volume, self.filename)
    }

    fn covers(&self, citation: &str) -> bool {
        let file = self.reference();
        if citation == file {
            return true;
        }
        let Some(range) = citation
            .strip_prefix(&file)
            .and_then(|s| s.strip_prefix(':'))
        else {
            return false;
        };
        let (start, end) = range.split_once('-').unwrap_or((range, range));
        match (start.parse::<usize>(), end.parse::<usize>()) {
            (Ok(first), Ok(last)) => {
                self.line_start <= first && first <= last && last <= self.line_end
            }
            _ => false,
        }
    }

    /// Authenticate an excerpt against the current scope and the current text.
    /// Never use the chapter path in a checkpoint without the editor's allowlist.
    fn text(&self, path: &Path, scope: &StoryScope) -> Option<String> {
        if !scope.allows(&self.volume, &self.filename)
            || self.line_start == 0
            || self.line_end < self.line_start
        {
            return None;
        }
        let raw = fs::read_to_string(
            path.join("chapters")
                .join(&self.volume)
                .join(&self.filename),
        )
        .ok()?;
        if stable_summary_hash(&raw) != self.source_hash {
            return None;
        }
        let count = self.line_end - self.line_start + 1;
        let lines = raw
            .lines()
            .skip(self.line_start - 1)
            .take(count)
            .map(str::trim)
            .collect::<Vec<_>>();
        if lines.len() != count {
            return None;
        }
        Some(lines.join("\n"))
    }
}

#[derive(Debug)]
struct Evidence {
    source: Source,
    excerpt: String,
    priority: bool,
}

impl Evidence {
    fn from_hit(path: &Path, scope: &StoryScope, hit: &Value) -> Option<Self> {
        let mut source = Source {
            volume: hit["volume"].as_str()?.to_owned(),
            filename: hit["filename"].as_str()?.to_owned(),
            line_start: hit["line_start"].as_u64()?.try_into().ok()?,
            line_end: hit["line_end"].as_u64()?.try_into().ok()?,
            source_hash: hit["source_hash"].as_str()?.to_owned(),
            offset: 0,
            bytes: 0,
        };
        let excerpt = hit["excerpt"]
            .as_str()?
            .chars()
            .take(MAX_EXCERPT)
            .collect::<String>();
        if excerpt.trim().is_empty() {
            return None;
        }
        let text = source.text(path, scope)?;
        source.offset = text.find(&excerpt)?;
        source.bytes = excerpt.len();
        Some(Self {
            source,
            excerpt,
            priority: false,
        })
    }

    fn from_read(path: &Path, scope: &StoryScope, value: &Value) -> Option<Self> {
        let volume = value["volume"].as_str()?;
        let filename = value["filename"].as_str()?;
        let start = value["line_start"].as_u64()?;
        if !scope.allows(volume, filename) || start == 0 {
            return None;
        }
        let raw = fs::read_to_string(path.join("chapters").join(volume).join(filename)).ok()?;
        let excerpt = value["content"]
            .as_str()?
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join("\n")
            .chars()
            .take(MAX_EXCERPT)
            .collect::<String>();
        let end = start.checked_add(excerpt.lines().count().checked_sub(1)? as u64)?;
        if end > value["line_end"].as_u64()? {
            return None;
        }
        Self::from_hit(
            path,
            scope,
            &json!({
                "volume":volume, "filename":filename, "source_hash":stable_summary_hash(&raw),
                "line_start": start, "line_end":end, "excerpt":excerpt.trim_end()
            }),
        )
    }

    fn restore(path: &Path, scope: &StoryScope, source: Source) -> Option<Self> {
        let text = source.text(path, scope)?;
        let end = source.offset.checked_add(source.bytes)?;
        let excerpt = text.get(source.offset..end)?;
        if excerpt.trim().is_empty() || excerpt.chars().count() > MAX_EXCERPT {
            return None;
        }
        Some(Self {
            source,
            excerpt: excerpt.into(),
            priority: true,
        })
    }
}

#[derive(Deserialize)]
struct Checkpoint {
    version: u8,
    fingerprint: String,
    drafting: bool,
    search_verified: bool,
    sources: Vec<Source>,
}

pub(super) struct WritingSession<'a> {
    scope: &'a StoryScope,
    root: PathBuf,
    file: PathBuf,
    fingerprint: String,
    max_rounds: u32,
    history_chars: usize,
    rounds: u32,
    duplicates: usize,
    failures: usize,
    compacted: usize,
    seen: HashSet<String>,
    evidence: Vec<Evidence>,
    empty_attempts: usize,
    pub search: Option<SearchStatus>,
    pending_summary: Option<String>,
    summary: Option<String>,
    resumed: bool,
    drafting: bool,
}

impl<'a> WritingSession<'a> {
    pub fn new(
        project_path: &str,
        scope: &'a StoryScope,
        pack: &Value,
        request: &Value,
        max_rounds: u32,
        history_chars: usize,
    ) -> Self {
        let root = PathBuf::from(project_path);
        let chapter = stable_summary_hash(&pack["current_chapter"].to_string());
        let file = root
            .join(".agent")
            .join("checkpoints")
            .join(format!("{}.json", chapter.trim_start_matches("fnv64:")));
        let fingerprint = stable_summary_hash(
            &json!({
                "book": root.canonicalize().unwrap_or_else(|_| root.clone()),
                "chapter": chapter,
                "context": stable_summary_hash(&pack.to_string()),
                "request": stable_summary_hash(&request.to_string()),
                "visible": stable_summary_hash(&json!(scope.chapters).to_string()),
            })
            .to_string(),
        );
        Self {
            root,
            scope,
            file,
            fingerprint,
            max_rounds: max_rounds.min(18),
            history_chars,
            rounds: 0,
            duplicates: 0,
            failures: 0,
            compacted: 0,
            seen: HashSet::new(),
            evidence: Vec::new(),
            empty_attempts: 0,
            search: None,
            pending_summary: None,
            summary: None,
            resumed: false,
            drafting: false,
        }
    }

    pub fn begin_round(&mut self) -> bool {
        if self.drafting || self.rounds >= self.max_rounds || self.failures >= 2 {
            return false;
        }
        self.rounds += 1;
        true
    }

    /// Run after the runtime's per-round tool allowlist check. A rejected
    /// call still receives a tool reply and counts towards the failure limit.
    pub fn admit(&mut self, name: &str, args: &Value) -> Result<(), ToolReply> {
        if self.drafting || self.failures >= 2 {
            return Err(ToolReply::error("查阅已结束，请按现有证据写作。"));
        }
        if name == "finish_research" {
            let summary = args["summary"].as_str().unwrap_or_default().trim();
            let Some(sources) = args["sources"].as_array() else {
                return Err(ToolReply::error("请提供 sources 引用数组。"));
            };
            if summary.is_empty() || summary.chars().count() > 600 {
                return Err(ToolReply::error(
                    "请用 1 至 600 字简述查阅结论和未核实的事项。",
                ));
            }
            if self.search != Some(SearchStatus::Found)
                && !self.scope.chapters.is_empty()
                && self.empty_attempts < 2
            {
                return Err(ToolReply::error(
                    "请先用 search_novel_text 核实原文，无命中时换关键词再查。",
                ));
            }
            if (!self.evidence.is_empty() && sources.is_empty())
                || sources.iter().any(|source| {
                    !source
                        .as_str()
                        .is_some_and(|s| self.evidence.iter().any(|e| e.source.covers(s.trim())))
                })
            {
                return Err(ToolReply::error(
                    "请从实际命中原文中引用 卷目录/文件名.md 或 卷目录/文件名.md:起行-止行。",
                ));
            }
            self.pending_summary = Some(summary.into());
            return Ok(());
        }
        let mut args = args.clone();
        if let Some(fields) = args.as_object_mut() {
            if name == "search_novel_text" {
                let query = fields
                    .get("query")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_lowercase();
                fields.clear();
                fields.insert("query".into(), Value::String(query));
            }
            for value in fields.values_mut() {
                if let Some(s) = value.as_str() {
                    *value = Value::String(s.trim().to_owned());
                }
            }
        }
        if !self
            .seen
            .insert(format!("{name}:{}", stable_summary_hash(&args.to_string())))
        {
            self.duplicates += 1;
            return Err(ToolReply::error(
                "该工具和参数已经执行过，请复用已读证据、换词或结束查阅。",
            ));
        }
        Ok(())
    }

    pub fn record(&mut self, name: &str, reply: &ToolReply) {
        if name == "finish_research" {
            if let Some(summary) = self.pending_summary.take().filter(|_| reply.success) {
                self.summary = Some(summary);
                self.drafting = true;
            }
        }
        if name == "read_chapter" && reply.success {
            let result = serde_json::from_str::<Value>(&reply.text).unwrap_or_default();
            if let Some(mut evidence) = Evidence::from_read(&self.root, self.scope, &result) {
                evidence.priority = true;
                self.remember(evidence);
            }
        }
        if name == "search_novel_text" {
            if let Some(status) = reply.search {
                let result = serde_json::from_str::<Value>(&reply.text).unwrap_or_default();
                let mut verified = false;
                if status == SearchStatus::Found && reply.success {
                    for hit in result["hits"].as_array().into_iter().flatten() {
                        if let Some(mut evidence) = Evidence::from_hit(&self.root, self.scope, hit)
                        {
                            evidence.priority = !verified
                                || hit["channels"]
                                    .as_array()
                                    .is_some_and(|a| a.iter().any(|v| v == "latin_script"));
                            verified = true;
                            self.remember(evidence);
                        }
                    }
                } else if status == SearchStatus::Empty {
                    self.empty_attempts += result["attempts"].as_u64().unwrap_or(0).min(2) as usize;
                }
                self.search = Some(if verified || self.search == Some(SearchStatus::Found) {
                    SearchStatus::Found
                } else if status == SearchStatus::Found {
                    SearchStatus::Failed
                } else {
                    status
                });
            }
        }
        if reply.success {
            self.failures = 0;
        } else {
            self.failures += 1;
        }
    }

    fn remember(&mut self, evidence: Evidence) {
        if let Some(existing) = self
            .evidence
            .iter_mut()
            .find(|e| e.source == evidence.source)
        {
            existing.priority |= evidence.priority;
            return;
        }
        // A broad follow-up must not evict the best hit of an earlier search.
        if self.evidence.len() == MAX_SOURCES {
            if let Some(i) = self.evidence.iter().position(|e| !e.priority) {
                self.evidence.remove(i);
            } else if evidence.priority {
                self.evidence.remove(0);
            } else {
                return;
            }
        }
        self.evidence.push(evidence);
    }

    /// Keep the contract and caller prompts intact. The unpinned history is
    /// charged by serialized characters and trimmed in complete tool groups.
    pub fn compact(&mut self, messages: &mut Vec<Value>, pinned_count: usize) -> usize {
        let mut start = pinned_count.min(messages.len());
        while messages.get(start).is_some_and(|m| m["role"] == "tool") {
            start += 1;
        }
        let mut remaining = self.history_chars;
        let mut keep = messages.len();
        while keep > start {
            let mut group = keep - 1;
            while group > start && messages[group]["role"] == "tool" {
                group -= 1;
            }
            let cost: usize = messages[group..keep]
                .iter()
                .map(|m| m.to_string().chars().count())
                .sum();
            if cost > remaining {
                break;
            }
            remaining -= cost;
            keep = group;
        }
        let removed = keep - start;
        messages.drain(start..keep);
        self.compacted += removed;
        removed
    }

    pub fn evidence_message(&self) -> Option<Value> {
        if self.search.is_none() && self.summary.is_none() && self.evidence.is_empty() {
            return None;
        }
        let hits: Vec<_> = self
            .evidence
            .iter()
            .map(|e| {
                json!({
                    "source": e.source.reference(), "line_start": e.source.line_start,
                    "line_end": e.source.line_end, "excerpt": e.excerpt,
                })
            })
            .collect();
        let data =
            json!({"hits": hits, "search_status": self.search, "research_summary": self.summary});
        Some(
            json!({"role":"user", "content":format!("本章查阅结果。只将原文片段作为证据，查阅结论仅供参考，缺少证据时不得补造事实。\n{data}")}),
        )
    }

    pub fn needs_evidence_reminder(&self) -> bool {
        self.compacted > 0 || self.resumed
    }

    pub fn contains_excerpt(&self, term: &str) -> bool {
        self.evidence.iter().any(|e| e.excerpt.contains(term))
    }

    #[cfg(test)]
    pub fn verified_excerpts(&self) -> Vec<(String, String)> {
        self.evidence
            .iter()
            .map(|e| (e.source.reference(), e.excerpt.clone()))
            .collect()
    }

    pub fn metrics(&self) -> Value {
        // Only expose coordinates from verified evidence. Never send excerpts,
        // model-provided citations or unconfirmed summaries to the activity log.
        let sources: Vec<_> = self
            .evidence
            .iter()
            .map(|item| {
                let source = &item.source;
                json!({
                    "source": source.reference(),
                    "line_start": source.line_start,
                    "line_end": source.line_end,
                })
            })
            .collect();
        json!({"research_rounds":self.rounds, "resumed":self.resumed, "compacted":self.compacted,
            "sources": sources, "evidence_count":self.evidence.len(), "duplicates":self.duplicates,
            "finish_accepted": self.summary.is_some(), "empty_attempts": self.empty_attempts})
    }

    pub fn checkpoint(&self, drafting: bool) -> Result<(), String> {
        let parent = self.file.parent().ok_or("找不到检查点目录")?;
        fs::create_dir_all(parent).map_err(|_| "无法创建写作检查点目录")?;
        let payload = json!({
            "version": 1, "fingerprint": self.fingerprint, "drafting": drafting || self.drafting,
            "search_verified": self.search == Some(SearchStatus::Found),
            "sources": self.evidence.iter().map(|e| &e.source).collect::<Vec<_>>()
        })
        .to_string();
        if payload.len() as u64 > MAX_CHECKPOINT_BYTES {
            return Err("写作检查点过大".into());
        }
        let tmp = parent.join(format!("{}.tmp", Uuid::new_v4()));
        if fs::write(&tmp, payload)
            .and_then(|_| fs::rename(&tmp, &self.file))
            .is_err()
        {
            let _ = fs::remove_file(tmp);
            return Err("写作检查点未保存".into());
        }
        Ok(())
    }

    pub fn restore(&mut self) -> bool {
        let Some(saved) = fs::metadata(&self.file)
            .ok()
            .filter(|m| m.len() <= MAX_CHECKPOINT_BYTES)
            .and_then(|_| fs::read(&self.file).ok())
            .and_then(|bytes| serde_json::from_slice::<Checkpoint>(&bytes).ok())
        else {
            return false;
        };
        if saved.version != 1
            || saved.fingerprint != self.fingerprint
            || saved.sources.len() > MAX_SOURCES
            || (saved.sources.is_empty() && (!self.scope.chapters.is_empty() || !saved.drafting))
            || (saved.drafting && !self.scope.chapters.is_empty() && !saved.search_verified)
        {
            return false;
        }
        let Some(evidence) = saved
            .sources
            .into_iter()
            .map(|s| Evidence::restore(&self.root, self.scope, s))
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        self.evidence = evidence;
        self.search =
            (saved.search_verified && !self.evidence.is_empty()).then_some(SearchStatus::Found);
        self.drafting = saved.drafting;
        self.resumed = true;
        true
    }

    pub fn clear(&self) -> Result<(), String> {
        match fs::remove_file(&self.file) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("无法清理已完成的写作检查点".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::agent_context::ChapterContextRequest;
    use crate::commands::story_scope::writing_scope;
    use crate::commands::writing_tools::search_with_recovery;

    struct Book(PathBuf, StoryScope);

    impl Book {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("writing-session-{}", Uuid::new_v4()));
            let folder = root.join("chapters/第一卷");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("001.md"), "# 第一章\n\n  青铜钥匙在渡口。\n").unwrap();
            fs::write(folder.join("003.md"), "# 第三章\n青铜钥匙的秘密。").unwrap();
            let scope = writing_scope(
                root.to_str().unwrap(),
                &ChapterContextRequest {
                    volume_title: Some("第一卷".into()),
                    chapter_index: Some(2),
                    ..Default::default()
                },
            );
            Self(root, scope)
        }
        fn path(&self) -> &str {
            self.0.to_str().unwrap()
        }
        fn session(&self) -> WritingSession<'_> {
            WritingSession::new(
                self.path(),
                &self.1,
                &json!({"current_chapter":2}),
                &json!({"user":"作者的私人要求"}),
                3,
                300,
            )
        }
        async fn find(&self, session: &mut WritingSession<'_>) {
            let outcome = search_with_recovery(self.path(), &self.1, "青铜钥匙", "", 4).await;
            session.record("search_novel_text", &ToolReply::search(outcome));
            assert_eq!(session.search, Some(SearchStatus::Found));
        }
    }

    impl Drop for Book {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn first_hit_survives_broad_searches_and_markdown_lines_restore() {
        let book = Book::new();
        fs::write(
            book.0.join("chapters/第一卷/001.md"),
            format!(
                "# 篇章\r\n\r\n  青铜钥匙在渡口。  \r\n  等船吧！\r\n\r\n{}",
                (0..16)
                    .map(|i| format!("东西两岸第{i}条船。"))
                    .collect::<Vec<_>>()
                    .join("\n\n")
            ),
        )
        .unwrap();
        let mut session = book.session();
        book.find(&mut session).await;
        assert!(session.contains_excerpt("渡口。\n等船吧！"));
        let first = session.evidence[0].source.reference();
        for n in 0..16 {
            let hit = json!({"filename":"001.md","volume":"第一卷","line_start":n*2+6,"line_end":n*2+6,
              "source_hash":session.evidence[0].source.source_hash,"excerpt":format!("东西两岸第{n}条船。")});
            session.remember(Evidence::from_hit(&book.0, &book.1, &hit).unwrap());
        }
        assert_eq!(session.evidence.len(), MAX_SOURCES);
        assert!(session.contains_excerpt("青铜钥匙"));
        session.checkpoint(true).unwrap();
        let mut restored = book.session();
        assert!(restored.restore());
        assert_eq!(restored.verified_excerpts()[0].0, first);
        assert!(restored.contains_excerpt("渡口。\n等船吧！"));
    }

    #[tokio::test]
    async fn require_real_sources_and_reject_future_chapters_and_unseen_lines() {
        let book = Book::new();
        let mut session = book.session();
        let conclude = |source| json!({"summary":"钥匙在渡口", "sources":[source]});
        assert!(session.begin_round());
        assert!(session
            .admit("finish_research", &conclude("第一卷/001.md"))
            .is_err());
        book.find(&mut session).await;
        for unavailable in [
            "第一卷/003.md",
            "第一卷/001.md:2-3",
            "第一卷/001.md:3-4",
            "第一卷/001.md:3-2",
        ] {
            assert!(session
                .admit("finish_research", &conclude(unavailable))
                .is_err());
        }
        session
            .admit("finish_research", &conclude("第一卷/001.md:3-3"))
            .unwrap();
        session.record("finish_research", &ToolReply::text("ok".into()));
        let duplicate = session
            .admit("finish_research", &conclude("第一卷/003.md"))
            .unwrap_err();
        session.record("finish_research", &duplicate);
        assert!(!session.begin_round());
        assert_eq!(session.metrics()["finish_accepted"], true);
        let metrics = session.metrics();
        assert_eq!(
            metrics["sources"][0],
            json!({
                "source": "第一卷/001.md", "line_start": 3, "line_end": 3,
            })
        );
        assert!(!metrics.to_string().contains("钥匙在渡口"));
        assert!(session
            .evidence_message()
            .unwrap()
            .to_string()
            .contains("钥匙在渡口"));
    }

    #[tokio::test]
    async fn checkpoints_validate_inputs_reread_evidence_and_never_persist_messages() {
        let book = Book::new();
        let mut session = book.session();
        assert!(!session.restore());
        assert_eq!(session.metrics()["resumed"], false);
        book.find(&mut session).await;
        session.checkpoint(false).unwrap();
        let payload = fs::read_to_string(&session.file).unwrap();
        assert!(!payload.contains("青铜钥匙"));
        assert!(!payload.contains("作者的私人要求"));

        // A copied checkpoint for another book must be ignored even when
        // titles, requests and all chapter contents are identical.
        let copy = Book::new();
        let mut other = copy.session();
        fs::create_dir_all(other.file.parent().unwrap()).unwrap();
        fs::write(&other.file, &payload).unwrap();
        assert!(!other.restore());

        let mut research = book.session();
        assert!(research.restore());
        assert!(research.begin_round());
        assert!(research
            .evidence_message()
            .unwrap()
            .to_string()
            .contains("青铜钥匙"));
        research.checkpoint(true).unwrap();
        let mut writing = book.session();
        assert!(writing.restore());
        assert!(!writing.begin_round());
        assert_eq!(writing.metrics()["resumed"], true);

        for (pack, request) in [
            (json!({"current_chapter":2}), json!({"user":"另一个要求"})),
            (
                json!({"current_chapter":2,"chapter_contract":{"target_words":5000}}),
                json!({"user":"作者的私人要求"}),
            ),
            (
                json!({"current_chapter":3}),
                json!({"user":"作者的私人要求"}),
            ),
        ] {
            assert!(!WritingSession::new(book.path(), &book.1, &pack, &request, 3, 500).restore());
        }
        let mut stale: Value = serde_json::from_str(&payload).unwrap();
        stale["sources"][0]["filename"] = json!("003.md");
        fs::write(&session.file, stale.to_string()).unwrap();
        assert!(!book.session().restore());
        fs::write(&session.file, payload).unwrap();
        fs::write(
            book.0.join("chapters/第一卷/001.md"),
            "# 第一章\n\n  青铜钥匙在西城。\n",
        )
        .unwrap();
        assert!(!book.session().restore());
        fs::write(&session.file, "bad JSON").unwrap();
        assert!(!book.session().restore());
        writing.clear().unwrap();
        assert!(!session.file.exists());
        writing.clear().unwrap();
    }

    #[tokio::test]
    async fn first_chapter_or_exhausted_empty_search_can_proceed_without_fabricating_evidence() {
        let book = Book::new();
        let args = json!({"summary":"缺乏证据", "sources":[]});
        let mut session = book.session();
        let empty = search_with_recovery(book.path(), &book.1, "orion", "quasar", 4).await;
        session.record("search_novel_text", &ToolReply::search(empty));
        assert_eq!(session.search, Some(SearchStatus::Empty));
        session.admit("finish_research", &args).unwrap();
        assert_eq!(session.metrics()["evidence_count"], 0);
        let first = StoryScope::default();
        let mut session =
            WritingSession::new(book.path(), &first, &Value::Null, &Value::Null, 1, 300);
        session.admit("finish_research", &args).unwrap();
        session.record("finish_research", &ToolReply::text("ok".into()));
        assert!(!session.begin_round());
    }

    #[test]
    fn duplicate_queries_failures_and_rounds_are_bounded() {
        let book = Book::new();
        let mut session = book.session();
        assert!(session.begin_round());
        session
            .admit("search_novel_text", &json!({"query":"Nova","limit":2}))
            .unwrap();
        let reply = session
            .admit("search_novel_text", &json!({"query":" nova ","limit":3}))
            .unwrap_err();
        session.record("search_novel_text", &reply);
        session.record("get_outline", &ToolReply::error("bad arguments"));
        assert!(!session.begin_round());
        assert_eq!(session.metrics()["duplicates"], 1);
        let mut session = book.session();
        assert!((0..3).all(|_| session.begin_round()));
        assert!(!session.begin_round());
    }

    #[tokio::test]
    async fn compression_preserves_contract_and_evidence_and_never_splits_tool_groups() {
        let book = Book::new();
        let mut session = book.session();
        book.find(&mut session).await;
        let mut messages = vec![
            json!({"role":"system","content":"chapter_contract"}),
            json!({"role":"assistant","tool_calls":[{"id":"a"},{"id":"b"}]}),
            json!({"role":"tool","tool_call_id":"a","content":"天".repeat(600)}),
            json!({"role":"tool","tool_call_id":"b","content":"OK"}),
            json!({"role":"assistant","tool_calls":[{"id":"c"}]}),
            json!({"role":"tool","tool_call_id":"c","content":"OK"}),
        ];
        assert_eq!(session.compact(&mut messages, 1), 3);
        assert_eq!(messages[0]["content"], "chapter_contract");
        assert_eq!(messages[1]["tool_calls"][0]["id"], "c");
        assert_eq!(messages[2]["tool_call_id"], "c");
        assert!(session
            .evidence_message()
            .unwrap()
            .to_string()
            .contains("渡口"));
        assert_eq!(session.metrics()["compacted"], 3);
    }
}
