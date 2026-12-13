use super::story_scope::StoryScope;
use super::summaries::stable_summary_hash;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

mod vectors;
use vectors::WordVectors;

const MAX_CHUNK_CHARS: usize = 700;
const CHUNK_OVERLAP_CHARS: usize = 100;
const DEFAULT_RESULT_LIMIT: usize = 8;
const MAX_RESULT_LIMIT: usize = 12;
const MAX_CACHED_PROJECTS: usize = if cfg!(mobile) { 1 } else { 2 };
const MAX_RESULTS_PER_CHAPTER: usize = 2;
const MAX_CACHED_INDEX_BYTES: usize = if cfg!(mobile) {
    32 * 1024 * 1024
} else {
    128 * 1024 * 1024
};

// Only the LRU lookup holds the global lock. Refreshes of different books and
// scoring of already captured snapshots can run concurrently.
type ProjectIndex = Arc<Mutex<NovelIndex>>;
static NOVEL_INDEX_CACHE: OnceLock<Mutex<VecDeque<(PathBuf, ProjectIndex)>>> = OnceLock::new();

#[derive(Default)]
struct NovelIndex {
    chapters: HashMap<PathBuf, Arc<IndexedChapter>>,
    vectors: WordVectors,
}

struct IndexedChapter {
    volume: String,
    filename: String,
    source_hash: String,
    title: String,
    title_terms: HashSet<String>,
    documents: Vec<SearchDocument>,
}

// All sorted terms share one UTF-8 buffer per paragraph. A 700-character
// paragraph emits at most 1,399 CJK terms (under 9 KiB), so u16 offsets
// and frequencies are sufficient even for four-byte characters.
struct SearchDocument {
    line_start: usize,
    line_end: usize,
    excerpt: String,
    terms: String,
    postings: Vec<Posting>,
    term_count: usize,
    embedding: Vec<f32>,
}

struct Posting {
    start: u16,
    end: u16,
    frequency: u16,
}

impl SearchDocument {
    fn frequency(&self, term: &str) -> usize {
        self.postings
            .binary_search_by(|posting| {
                self.terms[posting.start as usize..posting.end as usize].cmp(term)
            })
            .map(|index| self.postings[index].frequency as usize)
            .unwrap_or_default()
    }
}

#[derive(Serialize)]
struct NovelSearchHit<'a> {
    volume: &'a str,
    filename: &'a str,
    title: &'a str,
    source_hash: &'a str,
    line_start: usize,
    line_end: usize,
    score: f64,
    channels: Vec<&'static str>,
    excerpt: &'a str,
}

pub async fn search_novel_text(
    project_path: String,
    query: String,
    requested_limit: Option<usize>,
) -> Result<Vec<serde_json::Value>, String> {
    search(project_path, query, requested_limit, None).await
}

pub async fn search_scoped(
    project_path: String,
    query: String,
    requested_limit: Option<usize>,
    scope: StoryScope,
) -> Result<Vec<serde_json::Value>, String> {
    search(project_path, query, requested_limit, Some(scope)).await
}

async fn search(
    project_path: String,
    query: String,
    requested_limit: Option<usize>,
    scope: Option<StoryScope>,
) -> Result<Vec<serde_json::Value>, String> {
    tokio::task::spawn_blocking(move || {
        search_novel_text_sync(&project_path, &query, requested_limit, scope.as_ref())
    })
    .await
    .map_err(|error| format!("章节检索任务失败: {error}"))?
}

fn project_index(root: &Path) -> ProjectIndex {
    let mut projects = NOVEL_INDEX_CACHE
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let entry = projects
        .iter()
        .position(|(path, _)| path == root)
        .and_then(|position| projects.remove(position))
        .unwrap_or_else(|| (root.to_owned(), ProjectIndex::default()));
    let index = entry.1.clone();
    projects.push_front(entry);
    projects.truncate(MAX_CACHED_PROJECTS);
    index
}

impl NovelIndex {
    // Keep a single chapter under construction alongside the bounded cache.
    // The query snapshot contains sparse matches, not the book's postings,
    // embeddings or excerpts. The vector dictionary, paths, query features and
    // a single (possibly very large) chapter are outside the cache budget.
    fn scan(
        &mut self,
        root: &Path,
        scope: Option<&StoryScope>,
        query: &str,
        terms: &[String],
        budget_bytes: usize,
    ) -> Result<QuerySnapshot, String> {
        let directory = root.join("chapters");
        let mut paths = Vec::new();
        collect_chapter_paths(&directory, &mut paths, 0)?;
        if let Some(scope) = scope {
            // Only use paths discovered as regular files. Never follow an
            // arbitrary path from a scope or let a root-level file masquerade
            // as a chapter in a volume named "chapters".
            let mut available: HashSet<_> = paths.into_iter().collect();
            paths = scope
                .chapters
                .iter()
                .rev()
                .filter(|chapter| scope.allows(&chapter.volume, &chapter.filename))
                .filter_map(|chapter| {
                    available.take(&directory.join(&chapter.volume).join(&chapter.filename))
                })
                .collect();
        } else {
            paths.sort_unstable_by(|a, b| b.cmp(a));
        }
        if self.vectors.refresh(root)? {
            // A change of coordinate space invalidates all existing projections.
            self.chapters.clear();
        }
        let request = SearchQuery {
            query,
            terms,
            embedding: self.vectors.project(query),
            entities: normalized_hints(scope.map(|scope| &scope.entities)),
            events: normalized_hints(scope.map(|scope| &scope.events)),
            phrase_query: query.chars().nth(1).is_some(),
            latin_requested: scope.is_some() && requests_latin_text(query),
        };
        let mut snapshot = QuerySnapshot {
            frequencies: vec![0; terms.len()],
            ..Default::default()
        };
        // Move the old cache out. On any read error the unvisited entries
        // are dropped, and only already verified in-budget chapters survive.
        let mut pending = std::mem::take(&mut self.chapters);
        let mut eviction = paths.iter().rev();
        // Discard deleted or out-of-scope chapters before reserving space.
        let visible: HashSet<_> = paths.iter().map(PathBuf::as_path).collect();
        pending.retain(|path, _| visible.contains(path.as_path()));
        drop(visible);
        let mut pending_bytes = pending
            .values()
            .map(|ch| ch.estimated_bytes())
            .sum::<usize>();
        let mut remaining = budget_bytes;
        for path in &paths {
            let volume = path
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy();
            let filename = path.file_name().unwrap_or_default().to_string_lossy();
            // File size and modification time can both survive a same-length
            // overwrite on mobile filesystems. Hash before reusing postings.
            let content = fs::read_to_string(path)
                .map_err(|error| format!("读取章节失败 {volume}/{filename}: {error}"))?;
            let source_hash = stable_summary_hash(&content);
            let cached = pending.remove(path);
            if let Some(old) = &cached {
                pending_bytes -= old.estimated_bytes();
            }
            let chapter = cached
                .filter(|ch| ch.source_hash == source_hash)
                .unwrap_or_else(|| {
                    Arc::new(IndexedChapter::build(
                        volume.into_owned(),
                        filename.into_owned(),
                        source_hash,
                        &content,
                        &self.vectors,
                    ))
                });
            snapshot.observe(path, &chapter, &request);
            let size = chapter.estimated_bytes();
            if size <= remaining {
                remaining -= size;
                // Free unvisited older indexes before caching a new one.
                while pending_bytes > remaining {
                    let Some(oldest) = eviction.next() else { break };
                    if let Some(evicted) = pending.remove(oldest) {
                        pending_bytes -= evicted.estimated_bytes();
                    }
                }
                self.chapters.insert(path.clone(), chapter);
            }
        }
        Ok(snapshot)
    }

    #[cfg(test)]
    fn estimated_bytes(&self) -> usize {
        self.chapters.values().fold(0usize, |total, chapter| {
            total.saturating_add(chapter.estimated_bytes())
        })
    }
}

impl IndexedChapter {
    fn estimated_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.volume.capacity())
            .saturating_add(self.filename.capacity())
            .saturating_add(self.source_hash.capacity())
            .saturating_add(self.title.capacity())
            .saturating_add(
                self.title_terms
                    .capacity()
                    .saturating_mul(std::mem::size_of::<String>()),
            )
            .saturating_add(self.title_terms.iter().map(String::capacity).sum::<usize>())
            .saturating_add(
                self.documents
                    .capacity()
                    .saturating_mul(std::mem::size_of::<SearchDocument>()),
            )
            .saturating_add(self.documents.iter().fold(0usize, |total, document| {
                total
                    .saturating_add(document.excerpt.capacity())
                    .saturating_add(document.terms.capacity())
                    .saturating_add(
                        document
                            .postings
                            .capacity()
                            .saturating_mul(std::mem::size_of::<Posting>()),
                    )
                    .saturating_add(
                        document
                            .embedding
                            .capacity()
                            .saturating_mul(std::mem::size_of::<f32>()),
                    )
            }))
    }

    fn build(
        volume: String,
        filename: String,
        source_hash: String,
        content: &str,
        vectors: &WordVectors,
    ) -> Self {
        let title = content
            .lines()
            .next()
            .and_then(|line| line.trim_start().strip_prefix('#'))
            .map(|line| line.trim_start_matches('#').trim().to_owned())
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| filename.trim_end_matches(".md").to_string());
        let title_terms = tokenize(&title, TokenMode::Document).into_iter().collect();
        let documents = chapter_chunks(content)
            .into_iter()
            .map(|(line_start, line_end, excerpt)| {
                let mut terms = tokenize(&excerpt, TokenMode::Document);
                let term_count = terms.len();
                terms.sort_unstable();
                let mut packed = String::new();
                let mut postings = Vec::new();
                for group in terms.chunk_by(|a, b| a == b) {
                    let start = packed.len();
                    packed.push_str(&group[0]);
                    postings.push(Posting {
                        start: start as u16,
                        end: packed.len() as u16,
                        frequency: group.len() as u16,
                    });
                }
                let embedding = vectors.project(&excerpt);
                SearchDocument {
                    line_start,
                    line_end,
                    excerpt,
                    terms: packed,
                    postings,
                    term_count,
                    embedding,
                }
            })
            .collect();
        Self {
            volume,
            filename,
            source_hash,
            title,
            title_terms,
            documents,
        }
    }
}

fn search_novel_text_sync(
    project_path: &str,
    query: &str,
    requested_limit: Option<usize>,
    scope: Option<&StoryScope>,
) -> Result<Vec<serde_json::Value>, String> {
    let query = query.trim().to_lowercase();
    let mut terms = tokenize(&query, TokenMode::Query);
    terms.sort_unstable();
    terms.dedup();
    if terms.is_empty() {
        return Ok(Vec::new());
    }

    let root = Path::new(project_path);
    let project = project_index(root);
    let snapshot = project
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .scan(root, scope, &query, &terms, MAX_CACHED_INDEX_BYTES)?;
    snapshot.results(requested_limit)
}

struct SearchQuery<'a> {
    query: &'a str,
    terms: &'a [String],
    embedding: Vec<f32>,
    entities: Vec<String>,
    events: Vec<String>,
    phrase_query: bool,
    latin_requested: bool,
}

#[derive(Default)]
struct QuerySnapshot {
    frequencies: Vec<usize>,
    count: usize,
    total_length: usize,
    chapters: Vec<ChapterMatches>,
}

struct ChapterMatches {
    path: PathBuf,
    volume: String,
    filename: String,
    title: String,
    source_hash: String,
    cached: Weak<IndexedChapter>,
    documents: Vec<DocumentMatch>,
}

struct DocumentMatch {
    index: usize,
    line_start: usize,
    line_end: usize,
    term_count: usize,
    // Store only nonzero term frequencies in the original query order.
    terms: Vec<(usize, u16)>,
    title_matches: usize,
    title_phrase: bool,
    similarity: Option<f64>,
    latin: bool,
    phrase: bool,
    entity: bool,
    event: bool,
}

impl DocumentMatch {
    fn score(&self, idf: &[f64], average_length: f64) -> f64 {
        let normalization = 1.2 * (0.25 + 0.75 * self.term_count as f64 / average_length);
        let mut score: f64 = self
            .terms
            .iter()
            .map(|&(term, frequency)| {
                let frequency = f64::from(frequency);
                idf[term] * frequency * 2.2 / (frequency + normalization)
            })
            .sum();
        // Preserve the old floating-point addition order, including ties.
        for _ in 0..self.title_matches {
            score += 1.5;
        }
        if self.title_phrase {
            score += 3.0;
        }
        if let Some(similarity) = self.similarity {
            score += 4.0 * similarity;
        }
        if self.latin {
            score += 3.0;
        }
        if self.phrase {
            score += 1.5;
        }
        if self.entity {
            score += 2.0;
        }
        if self.event {
            score += 3.0;
        }
        score
    }

    fn channels(&self) -> Vec<&'static str> {
        let mut channels = Vec::new();
        if !self.terms.is_empty() || self.title_matches > 0 || self.title_phrase {
            channels.push("bm25");
        }
        if self.similarity.is_some() {
            channels.push("vector");
        }
        if self.latin {
            channels.push("latin_script");
        }
        if self.entity {
            channels.push("entity");
        }
        if self.event {
            channels.push("event");
        }
        channels
    }
}

struct RankedHit<'a> {
    chapter: &'a ChapterMatches,
    document: &'a DocumentMatch,
    score: f64,
}

fn compare_hits(left: &RankedHit<'_>, right: &RankedHit<'_>) -> std::cmp::Ordering {
    right
        .score
        .total_cmp(&left.score)
        .then_with(|| left.chapter.volume.cmp(&right.chapter.volume))
        .then_with(|| left.chapter.filename.cmp(&right.chapter.filename))
        .then_with(|| left.document.line_start.cmp(&right.document.line_start))
}

impl QuerySnapshot {
    fn observe(&mut self, path: &Path, chapter: &Arc<IndexedChapter>, request: &SearchQuery<'_>) {
        let mut documents = Vec::new();
        for (index, doc) in chapter.documents.iter().enumerate() {
            // All readable documents count towards BM25, even non-matches.
            self.count += 1;
            self.total_length += doc.term_count;
            let mut terms = Vec::new();
            for (term_index, term) in request.terms.iter().enumerate() {
                let frequency = doc.frequency(term);
                if frequency > 0 {
                    self.frequencies[term_index] += 1;
                    terms.push((term_index, frequency as u16));
                }
            }
            let title_matches = if index == 0 {
                request
                    .terms
                    .iter()
                    .filter(|term| chapter.title_terms.contains(*term))
                    .count()
            } else {
                0
            };
            let title_phrase = index == 0 && chapter.title.to_lowercase().contains(request.query);
            let similarity = vectors::similarity(&request.embedding, &doc.embedding);
            let latin = request.latin_requested && has_latin_word(&doc.excerpt);
            if terms.is_empty()
                && title_matches == 0
                && !title_phrase
                && similarity.is_none()
                && !latin
            {
                continue;
            }
            // Entity and event hints alone are never evidence for an unrelated query.
            let text = doc.excerpt.to_lowercase();
            documents.push(DocumentMatch {
                index,
                line_start: doc.line_start,
                line_end: doc.line_end,
                term_count: doc.term_count,
                terms,
                title_matches,
                title_phrase,
                similarity,
                latin,
                phrase: request.phrase_query && text.contains(request.query),
                entity: request.entities.iter().any(|hint| text.contains(hint)),
                event: request.events.iter().any(|hint| text.contains(hint)),
            });
        }
        if !documents.is_empty() {
            self.chapters.push(ChapterMatches {
                path: path.to_owned(),
                volume: chapter.volume.clone(),
                filename: chapter.filename.clone(),
                title: chapter.title.clone(),
                source_hash: chapter.source_hash.clone(),
                cached: Arc::downgrade(chapter),
                documents,
            });
        }
    }

    fn results(&self, requested_limit: Option<usize>) -> Result<Vec<serde_json::Value>, String> {
        if self.count == 0 {
            return Ok(Vec::new());
        }
        let average_length = (self.total_length as f64 / self.count as f64).max(1.0);
        let idf: Vec<_> = self
            .frequencies
            .iter()
            .map(|&frequency| ((self.count as f64 + 1.0) / (frequency as f64 + 0.5)).ln())
            .collect();
        let result_limit = requested_limit
            .unwrap_or(DEFAULT_RESULT_LIMIT)
            .clamp(1, MAX_RESULT_LIMIT);
        let mut scored = Vec::new();
        for chapter in &self.chapters {
            let mut chapter_hits = chapter
                .documents
                .iter()
                .map(|document| RankedHit {
                    chapter,
                    document,
                    score: document.score(&idf, average_length),
                })
                .collect::<Vec<_>>();
            chapter_hits.sort_by(compare_hits);
            let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(MAX_RESULTS_PER_CHAPTER);
            for hit in chapter_hits {
                let doc = hit.document;
                if ranges.iter().any(|(start, end)| {
                    let overlap_start = (*start).max(doc.line_start);
                    let overlap_end = (*end).min(doc.line_end);
                    if overlap_start > overlap_end {
                        return false;
                    }
                    let overlap = overlap_end - overlap_start + 1;
                    let shorter_range = (end - start + 1).min(doc.line_end - doc.line_start + 1);
                    overlap * 2 >= shorter_range
                }) {
                    continue;
                }
                ranges.push((doc.line_start, doc.line_end));
                scored.push(hit);
                if ranges.len() == MAX_RESULTS_PER_CHAPTER {
                    break;
                }
            }
        }
        scored.sort_by(compare_hits);
        scored.truncate(result_limit);
        // Resolve only the selected excerpts, once per winning chapter. A
        // concurrent refresh can evict a cache entry after the scan. Never
        // combine scores and quotations from different versions of a file.
        let mut results = vec![serde_json::Value::Null; scored.len()];
        for (position, hit) in scored.iter().enumerate() {
            if !results[position].is_null() {
                continue;
            }
            let chapter = hit.chapter;
            let cached = chapter.cached.upgrade();
            let chunks = if cached.is_none() {
                let content = fs::read_to_string(&chapter.path).map_err(|error| {
                    format!(
                        "回读章节失败 {}/{}: {error}",
                        chapter.volume, chapter.filename
                    )
                })?;
                if stable_summary_hash(&content) != chapter.source_hash {
                    return Err(format!(
                        "检索期间章节已变更，请重新检索 {}/{}",
                        chapter.volume, chapter.filename
                    ));
                }
                chapter_chunks(&content)
            } else {
                Vec::new()
            };
            for (index, selected) in scored.iter().enumerate().skip(position) {
                if !std::ptr::eq(selected.chapter, chapter) {
                    continue;
                }
                let doc = selected.document;
                // Index is needed for overlapping chunks on the same long line.
                let excerpt = if let Some(cached) = &cached {
                    cached
                        .documents
                        .get(doc.index)
                        .map(|part| part.excerpt.as_str())
                } else {
                    chunks
                        .get(doc.index)
                        .map(|(_, _, excerpt)| excerpt.as_str())
                }
                .ok_or_else(|| {
                    format!("无法定位检索片段 {}/{}", chapter.volume, chapter.filename)
                })?;
                results[index] = serde_json::to_value(NovelSearchHit {
                    volume: &chapter.volume,
                    filename: &chapter.filename,
                    title: &chapter.title,
                    source_hash: &chapter.source_hash,
                    line_start: doc.line_start,
                    line_end: doc.line_end,
                    score: selected.score,
                    channels: doc.channels(),
                    excerpt,
                })
                .map_err(|error| format!("序列化章节检索结果失败: {error}"))?;
            }
        }
        Ok(results)
    }
}

pub(super) fn requests_latin_text(text: &str) -> bool {
    ["英文", "英语", "拉丁字母", "西文字母"]
        .iter()
        .any(|term| text.contains(term))
}

pub(super) fn has_latin_word(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| word.len() >= 2)
}

fn normalized_hints(hints: Option<&Vec<String>>) -> Vec<String> {
    hints
        .into_iter()
        .flatten()
        .map(|hint| hint.trim())
        .filter(|hint| !hint.is_empty())
        .map(str::to_lowercase)
        .collect()
}

// Discover regular files without following directory symlinks.

fn collect_chapter_paths(
    directory: &Path,
    results: &mut Vec<PathBuf>,
    depth: usize,
) -> Result<(), String> {
    if !directory
        .try_exists()
        .map_err(|error| format!("访问章节目录失败 {}: {error}", directory.display()))?
    {
        return Ok(());
    }

    let entries = fs::read_dir(directory)
        .map_err(|error| format!("读取章节目录失败 {}: {error}", directory.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("遍历章节目录失败: {error}"))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("读取章节文件类型失败: {error}"))?;
        if file_type.is_dir() && depth == 0 {
            collect_chapter_paths(&path, results, depth + 1)?;
        } else if file_type.is_file() && path.extension().is_some_and(|extension| extension == "md")
        {
            results.push(path);
        }
    }
    Ok(())
}

fn chapter_chunks(content: &str) -> Vec<(usize, usize, String)> {
    let mut chunks = Vec::new();
    let mut pending_lines = Vec::new();
    let mut pending_chars = 0;
    let mut pending_start = 0;

    let flush = |chunks: &mut Vec<(usize, usize, String)>,
                 lines: &mut Vec<String>,
                 chars: &mut usize,
                 start: &mut usize,
                 end: usize| {
        if lines.is_empty() {
            return;
        }
        chunks.push((*start, end, lines.join("\n")));
        lines.clear();
        *chars = 0;
    };

    for (index, line) in content.lines().enumerate() {
        let line_number = index + 1;
        let trimmed = line.trim();
        if index == 0 && trimmed.starts_with('#') {
            continue;
        }
        if trimmed.is_empty() {
            flush(
                &mut chunks,
                &mut pending_lines,
                &mut pending_chars,
                &mut pending_start,
                line_number.saturating_sub(1),
            );
            continue;
        }

        if pending_lines.is_empty() {
            pending_start = line_number;
        }
        let line_chars = trimmed.chars().count();
        if !pending_lines.is_empty() && pending_chars.saturating_add(line_chars) > MAX_CHUNK_CHARS {
            flush(
                &mut chunks,
                &mut pending_lines,
                &mut pending_chars,
                &mut pending_start,
                line_number.saturating_sub(1),
            );
            pending_start = line_number;
        }

        if line_chars > MAX_CHUNK_CHARS {
            flush(
                &mut chunks,
                &mut pending_lines,
                &mut pending_chars,
                &mut pending_start,
                line_number.saturating_sub(1),
            );
            let chars = trimmed.chars().collect::<Vec<_>>();
            let stride = MAX_CHUNK_CHARS - CHUNK_OVERLAP_CHARS;
            for start in (0..chars.len()).step_by(stride) {
                let end = (start + MAX_CHUNK_CHARS).min(chars.len());
                chunks.push((line_number, line_number, chars[start..end].iter().collect()));
                if end == chars.len() {
                    break;
                }
            }
            continue;
        }

        pending_chars += line_chars;
        pending_lines.push(trimmed.to_string());
    }

    flush(
        &mut chunks,
        &mut pending_lines,
        &mut pending_chars,
        &mut pending_start,
        content.lines().count(),
    );
    chunks
}

enum TokenMode {
    Document,
    Query,
}

fn tokenize(text: &str, mode: TokenMode) -> Vec<String> {
    let mut terms = Vec::new();
    let mut ascii_word = String::new();
    let mut cjk_run = Vec::new();

    let flush_ascii = |terms: &mut Vec<String>, current: &mut String| {
        if !current.is_empty() {
            terms.push(current.to_lowercase());
            current.clear();
        }
    };
    let flush_cjk = |terms: &mut Vec<String>, current: &mut Vec<char>| {
        // Index individual characters for explicit single-character searches,
        // but never match a multi-character query on a shared surname alone.
        if matches!(mode, TokenMode::Document) || current.len() == 1 {
            terms.extend(current.iter().map(char::to_string));
        }
        terms.extend(
            current
                .windows(2)
                .map(|pair| pair.iter().copied().collect::<String>()),
        );
        current.clear();
    };

    for character in text.chars() {
        if is_cjk(character) {
            flush_ascii(&mut terms, &mut ascii_word);
            cjk_run.push(character);
        } else if character.is_alphanumeric() {
            flush_cjk(&mut terms, &mut cjk_run);
            ascii_word.push(character);
        } else {
            flush_ascii(&mut terms, &mut ascii_word);
            flush_cjk(&mut terms, &mut cjk_run);
        }
    }
    flush_ascii(&mut terms, &mut ascii_word);
    flush_cjk(&mut terms, &mut cjk_run);
    terms
}

fn is_cjk(character: char) -> bool {
    matches!(
        character as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2FA1F
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestBook {
        root: PathBuf,
        volume: PathBuf,
    }

    impl TestBook {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("novel-index-{}", uuid::Uuid::new_v4()));
            let volume = root.join("chapters").join("卷一");
            fs::create_dir_all(&volume).unwrap();
            Self { root, volume }
        }

        fn path(&self) -> String {
            self.root.to_str().unwrap().to_owned()
        }

        fn write(&self, chapter: &str, text: &str) {
            fs::write(self.volume.join(chapter), format!("# 篇章\n\n{text}\n")).unwrap();
        }
    }

    impl Drop for TestBook {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn scan_book(
        index: &mut NovelIndex,
        book: &TestBook,
        query: &str,
        scope: Option<&StoryScope>,
        budget: usize,
    ) -> Result<QuerySnapshot, String> {
        let query = query.trim().to_lowercase();
        let mut terms = tokenize(&query, TokenMode::Query);
        terms.sort_unstable();
        terms.dedup();
        index.scan(&book.root, scope, &query, &terms, budget)
    }

    #[test]
    fn refresh_reuses_unmodified_chapters_and_detects_same_length_edits_and_deletion() {
        let book = TestBook::new();
        book.write("001.md", "海泪");
        book.write("002.md", "雪夜");
        let mut index = NovelIndex::default();
        scan_book(&mut index, &book, "海泪", None, usize::MAX).unwrap();
        let initial = index.chapters.clone();
        let one = book.volume.join("001.md");
        let two = book.volume.join("002.md");
        book.write("001.md", "鲛珠");
        book.write("003.md", "烛火");
        scan_book(&mut index, &book, "鲛珠", None, usize::MAX).unwrap();
        assert_eq!(index.chapters.len(), 3);
        assert!(!Arc::ptr_eq(&initial[&one], &index.chapters[&one]));
        assert!(Arc::ptr_eq(&initial[&two], &index.chapters[&two]));
        assert_eq!(initial[&one].documents[0].excerpt, "海泪");
        assert_eq!(index.chapters[&one].documents[0].excerpt, "鲛珠");
        fs::remove_file(&two).unwrap();
        scan_book(&mut index, &book, "鲛珠", None, usize::MAX).unwrap();
        assert_eq!(index.chapters.len(), 2);
        assert!(!index.chapters.contains_key(&two));
    }

    #[tokio::test]
    async fn explicit_latin_script_hint_finds_prior_inscriptions_only() {
        use super::super::agent_context::ChapterContextRequest;
        use super::super::story_scope::writing_scope;
        let book = TestBook::new();
        book.write("001.md", "An inscription reads Per Aspera.");
        book.write("002.md", "下一站在石桥边。");
        book.write("003.md", "Later inscription in Latin.");
        let scope = writing_scope(
            &book.path(),
            &ChapterContextRequest {
                volume_folder: Some("卷一".into()),
                chapter_filename: Some("002.md".into()),
                chapter_index: Some(2),
                ..Default::default()
            },
        );
        let hits = search_scoped(book.path(), "英文铭文".into(), None, scope.clone())
            .await
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["filename"], "001.md");
        assert_eq!(hits[0]["channels"], serde_json::json!(["latin_script"]));
        assert!(search_scoped(book.path(), "石雕".into(), None, scope)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn thousand_chapter_search_keeps_top_k_scoped_and_detects_same_size_edit() {
        use super::super::agent_context::ChapterContextRequest;
        use super::super::story_scope::writing_scope;

        let book = TestBook::new();
        let filler = "雾港的渡口旁，船夫在清晨修补渔网，远处的风灯被海雾遮住。".repeat(105);
        for number in 1..=1000 {
            let text = if number == 500 {
                format!("{filler}\n\n藏宝图暗语是青铜钥匙，检索代号 bronzekey。")
            } else {
                filler.clone()
            };
            book.write(&format!("{number:03}.md"), &text);
        }
        book.write(
            "1002.md",
            &format!("{filler}\n\n藏宝图暗语是青铜钥匙，检索代号 bronzekey。"),
        );
        let scope = writing_scope(
            &book.path(),
            &ChapterContextRequest {
                volume_folder: Some("卷一".into()),
                chapter_filename: Some("1001.md".into()),
                chapter_index: Some(1001),
                ..Default::default()
            },
        );
        assert_eq!(scope.chapters.len(), 1000);
        let retained_chars: usize = filler.chars().count() * 1000 + 64;
        let started = std::time::Instant::now();
        let top = search_scoped(book.path(), "雾港 渡口 船夫".into(), Some(8), scope.clone())
            .await
            .unwrap();
        let cold = started.elapsed();
        assert_eq!(top.len(), 8);
        assert_eq!(
            top.iter()
                .map(|hit| hit["filename"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
            (1..=8).map(|n| format!("{n:03}.md")).collect::<Vec<_>>()
        );
        let started = std::time::Instant::now();
        let target = search_scoped(book.path(), "bronzekey".into(), Some(8), scope.clone())
            .await
            .unwrap();
        let warm = started.elapsed();
        assert_eq!(target.len(), 1);
        assert_eq!(target[0]["filename"], "500.md");
        let old_len = fs::metadata(book.volume.join("500.md")).unwrap().len();
        let edited = fs::read_to_string(book.volume.join("500.md"))
            .unwrap()
            .replace("青铜钥匙", "白银钥匙")
            .replace("bronzekey", "silverkey");
        fs::write(book.volume.join("500.md"), edited).unwrap();
        assert_eq!(
            fs::metadata(book.volume.join("500.md")).unwrap().len(),
            old_len
        );
        assert!(
            search_scoped(book.path(), "bronzekey".into(), Some(8), scope.clone(),)
                .await
                .unwrap()
                .is_empty()
        );
        let rewritten = search_scoped(book.path(), "silverkey".into(), Some(8), scope)
            .await
            .unwrap();
        assert_eq!(rewritten.len(), 1);
        assert_eq!(rewritten[0]["filename"], "500.md");
        let cached = project_index(Path::new(&book.path()));
        assert!(cached.lock().unwrap().estimated_bytes() <= MAX_CACHED_INDEX_BYTES);
        println!(
            "long-novel search corpus: chapters=1000 source_chars≈{retained_chars} cold_ms={} warm_ms={} edited_same_size=true top_k=8 future_leak=0",
            cold.as_millis(),
            warm.as_millis()
        );
    }

    #[test]
    fn bounded_cache_keeps_recent_chapters_without_affecting_source_indexes() {
        let book = TestBook::new();
        let mut index = NovelIndex::default();
        for number in 1..=3 {
            book.write(&format!("{number:03}.md"), "渡口有旧船。");
        }
        let one = book.volume.join("001.md");
        let two = book.volume.join("002.md");
        let three = book.volume.join("003.md");
        let full = scan_book(&mut index, &book, "渡口", None, usize::MAX)
            .unwrap()
            .results(None)
            .unwrap();
        let size = index.chapters[&two].estimated_bytes();
        let partial = scan_book(&mut index, &book, "渡口", None, size * 2).unwrap();
        assert_eq!(full, partial.results(None).unwrap());
        assert!(index.chapters.contains_key(&three));
        assert!(index.chapters.contains_key(&two));
        assert!(!index.chapters.contains_key(&one));
        assert!(index.estimated_bytes() <= size * 2);
        // A snapshot must never own the indexes dropped by cache eviction.
        assert_eq!(
            partial
                .chapters
                .iter()
                .filter(|item| item.cached.upgrade().is_some())
                .count(),
            2
        );
        book.write("004.md", "渡口有旧船。");
        let newest = book.volume.join("004.md");
        let next = scan_book(&mut index, &book, "渡口", None, size).unwrap();
        assert_eq!(index.chapters.len(), 1);
        assert!(index.chapters.contains_key(&newest));
        assert_eq!(next.results(None).unwrap().len(), 4);
        assert_eq!(full, partial.results(None).unwrap());
    }

    #[test]
    fn sparse_bm25_preserves_nonmatching_lengths_frequencies_and_title_boosts() {
        let book = TestBook::new();
        fs::write(
            book.volume.join("001.md"),
            "# amber\n\namber amber\n\nx y z\n",
        )
        .unwrap();
        book.write("002.md", "amber");
        let mut index = NovelIndex::default();
        let snapshot = scan_book(&mut index, &book, "amber", None, 0).unwrap();
        // Three documents have lengths 2, 3, 1. The unmatched document still
        // contributes to corpus size and to the mean length of two words.
        assert_eq!(snapshot.count, 3);
        assert_eq!(snapshot.total_length, 6);
        assert_eq!(snapshot.frequencies, [2]);
        let hits = snapshot.results(None).unwrap();
        assert_eq!(hits.len(), 2);
        let idf = (4.0_f64 / 2.5).ln();
        let expected_first = idf * 2.0 * 2.2 / (2.0 + 1.2) + 1.5 + 3.0 + 1.5;
        let expected_second = idf * 2.2 / (1.0 + 1.2 * (0.25 + 0.75 / 2.0)) + 1.5;
        assert_eq!(hits[0]["filename"], "001.md");
        assert_eq!(hits[0]["excerpt"], "amber amber");
        assert_eq!(hits[0]["score"].as_f64(), Some(expected_first));
        assert_eq!(hits[1]["score"].as_f64(), Some(expected_second));
    }

    #[test]
    fn sparse_scan_matches_full_cache_with_vectors_scope_and_overlapping_chunks() {
        use super::super::agent_context::ChapterContextRequest;
        use super::super::story_scope::writing_scope;

        let book = TestBook::new();
        book.write(
            "001.md",
            &format!(
                "{}海泪藏在渡口。\n\n渡口的海泪。\n\n沈青出示海泪。",
                "雨".repeat(780)
            ),
        );
        book.write("002.md", "鲛珠是沈青的。\n\n鲛珠交给了掌柜。");
        book.write("003.md", "渡口屋檐刻着 Per Aspera。");
        book.write("004.md", "雪夜中，一只船驶出港。");
        fs::write(book.volume.join("005.md"), "# 海泪\n\n灯火未熄。").unwrap();
        book.write("006.md", "当前章不得进入搜索。");
        book.write("007.md", "后文海泪海泪海泪。");
        let mut scope = writing_scope(
            &book.path(),
            &ChapterContextRequest {
                volume_folder: Some("卷一".into()),
                chapter_filename: Some("006.md".into()),
                chapter_index: Some(6),
                ..Default::default()
            },
        );
        scope.entities = vec!["沈青".into()];
        scope.events = vec!["出示".into()];
        assert_eq!(scope.chapters.len(), 5);
        fs::write(book.volume.join("007.md"), [0xff]).unwrap();
        let config = book.root.join("config");
        fs::create_dir_all(&config).unwrap();
        fs::write(
            config.join("search_vectors.json"),
            r#"{"海泪":[1,0],"鲛珠":[1,0],"雪夜":[0,1]}"#,
        )
        .unwrap();

        for query in ["海泪", "英文铭文", "渡口 海泪", "船", "虚无"] {
            let mut full_index = NovelIndex::default();
            let full = scan_book(&mut full_index, &book, query, Some(&scope), usize::MAX).unwrap();
            let expected = full.results(Some(12)).unwrap();
            assert_eq!(full_index.chapters.len(), 5);
            if query == "海泪" {
                assert!(expected
                    .iter()
                    .any(|hit| hit["filename"] == "002.md" && hit["channels"][0] == "vector"));
                assert!(expected
                    .iter()
                    .any(|hit| hit["filename"] == "005.md" && hit["channels"][0] == "bm25"));
            }
            if query == "英文铭文" {
                assert_eq!(expected[0]["channels"], serde_json::json!(["latin_script"]));
            }
            let mut small = NovelIndex::default();
            for budget in [
                0,
                full_index.chapters[&book.volume.join("005.md")].estimated_bytes(),
            ] {
                let partial = scan_book(&mut small, &book, query, Some(&scope), budget).unwrap();
                assert!(small.estimated_bytes() <= budget);
                assert_eq!(partial.count, full.count);
                assert_eq!(partial.frequencies, full.frequencies);
                assert_eq!(
                    partial.results(Some(12)).unwrap(),
                    expected,
                    "query={query} budget={budget}"
                );
                assert_eq!(
                    partial.results(Some(1)).unwrap(),
                    full.results(Some(1)).unwrap()
                );
            }
        }
        let mut index = NovelIndex::default();
        let matches = scan_book(&mut index, &book, "藏在", Some(&scope), 0).unwrap();
        let results = matches.results(None).unwrap();
        assert_eq!(results[0]["line_start"], 3);
        assert!(results[0]["excerpt"]
            .as_str()
            .unwrap()
            .ends_with("海泪藏在渡口。"));
    }

    #[test]
    fn partial_scan_and_uncached_reread_fail_without_stale_results_or_oversized_cache() {
        let book = TestBook::new();
        for n in 1..=5 {
            book.write(&format!("{n:03}.md"), "海泪在旧仓。");
        }
        let mut index = NovelIndex::default();
        scan_book(&mut index, &book, "海泪", None, usize::MAX).unwrap();
        let budget = index.chapters[&book.volume.join("005.md")].estimated_bytes();
        fs::write(book.volume.join("002.md"), [0xff]).unwrap();
        let error = scan_book(&mut index, &book, "海泪", None, budget)
            .err()
            .unwrap();
        assert!(error.contains("002.md"));
        assert!(index.estimated_bytes() <= budget);
        assert_eq!(index.chapters.len(), 1);
        assert!(index.chapters.contains_key(&book.volume.join("005.md")));

        book.write("002.md", "海泪在旧仓。");
        let snapshot = scan_book(&mut index, &book, "海泪", None, 0).unwrap();
        assert!(index.chapters.is_empty());
        assert!(snapshot
            .chapters
            .iter()
            .all(|ch| ch.cached.upgrade().is_none()));
        book.write("002.md", "鲛珠在旧仓。");
        assert!(snapshot.results(None).unwrap_err().contains("002.md"));
        // Only winning chapters are reread. The excluded edit cannot change
        // a frozen ranking or the selected quote.
        assert_eq!(snapshot.results(Some(1)).unwrap()[0]["filename"], "001.md");
        fs::remove_file(book.volume.join("001.md")).unwrap();
        assert!(snapshot.results(None).unwrap_err().contains("001.md"));
        let next = scan_book(&mut index, &book, "海泪", None, 0).unwrap();
        assert_eq!(next.results(None).unwrap().len(), 3);
    }

    #[tokio::test]
    async fn scoped_ranking_uses_only_prior_chapters_even_after_global_search() {
        use super::super::agent_context::ChapterContextRequest;
        use super::super::story_scope::writing_scope;

        let book = TestBook::new();
        book.write("001.md", "顾安拿着玉佩赶路。");
        book.write("002.md", "沈青拿着玉佩祭祖。");
        book.write("003.md", "沈青拿着玉佩赶路。");
        book.write("004.md", "沈青玉佩玉佩祭祖，凶手现身。");
        let request = ChapterContextRequest {
            volume_folder: Some("卷一".into()),
            chapter_filename: Some("003.md".into()),
            chapter_index: Some(3),
            involved_characters: vec!["沈青".into()],
            ..Default::default()
        };
        let mut scope = writing_scope(&book.path(), &request);
        scope.events = vec!["祭祖".into()];
        let full = search_novel_text(book.path(), "玉佩".into(), None)
            .await
            .unwrap();
        assert_eq!(full.len(), 4);
        let scoped = search_scoped(book.path(), "玉佩".into(), None, scope.clone())
            .await
            .unwrap();
        assert_eq!(scoped.len(), 2);
        assert_eq!(scoped[0]["filename"], "002.md");
        assert_eq!(
            scoped[0]["channels"],
            serde_json::json!(["bm25", "entity", "event"])
        );
        assert_eq!(
            scoped[0]["source_hash"],
            stable_summary_hash("# 篇章\n\n沈青拿着玉佩祭祖。\n")
        );
        fs::write(book.volume.join("004.md"), [0xff]).unwrap();
        let after = search_scoped(book.path(), "玉佩".into(), None, scope)
            .await
            .unwrap();
        assert_eq!(scoped, after);
        let error = search_novel_text(book.path(), "玉佩".into(), None)
            .await
            .unwrap_err();
        assert!(error.contains("004.md"));
    }

    #[tokio::test]
    async fn optional_word_vectors_find_synonyms_and_refresh_cached_projections() {
        let book = TestBook::new();
        book.write("001.md", "鲛珠");
        book.write("002.md", "雪夜");
        let search = || search_novel_text(book.path(), "海泪".into(), None);
        assert!(search().await.unwrap().is_empty());
        let config = book.root.join("config");
        fs::create_dir_all(&config).unwrap();
        let path = config.join("search_vectors.json");
        fs::write(&path, r#"{"鲛珠":[1,0],"雪夜":[0,1],"海泪":[2,0]}"#).unwrap();
        let results = search().await.unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["filename"], "001.md");
        assert_eq!(results[0]["channels"], serde_json::json!(["vector"]));
        fs::write(&path, r#"{"鲛珠":[0,1],"雪夜":[1,0],"海泪":[2,0]}"#).unwrap();
        assert_eq!(search().await.unwrap()[0]["filename"], "002.md");
        fs::write(&path, r#"{"鲛珠":[1,0],"海泪":[1]}"#).unwrap();
        assert!(search().await.unwrap_err().contains("search_vectors.json"));
        fs::remove_file(path).unwrap();
        assert!(search().await.unwrap().is_empty());
    }

    #[test]
    fn tokenizer_matches_chinese_bigrams_and_english_words() {
        let terms = tokenize("林默找到星核，Nova waits", TokenMode::Query);

        assert!(terms.contains(&"林默".to_string()));
        assert!(terms.contains(&"找到".to_string()));
        assert!(terms.contains(&"星核".to_string()));
        assert!(terms.contains(&"nova".to_string()));
        assert!(terms.contains(&"waits".to_string()));
    }

    #[tokio::test]
    async fn chinese_name_does_not_match_a_shared_surname_without_an_explicit_single_char_query() {
        let book = TestBook::new();
        book.write("001.md", "沈青前往灯塔。");
        book.write("002.md", "沈清回到码头。");
        let name = search_novel_text(book.path(), "沈青".into(), None)
            .await
            .unwrap();
        assert_eq!(name.len(), 1);
        assert_eq!(name[0]["filename"], "001.md");
        let surname = search_novel_text(book.path(), "沈".into(), None)
            .await
            .unwrap();
        assert_eq!(surname.len(), 2);
    }

    #[test]
    fn chapter_chunks_keep_source_line_numbers_and_overlap_long_lines() {
        let content = format!("# 标题\n\n{}\n", "甲".repeat(MAX_CHUNK_CHARS + 20));
        let chunks = chapter_chunks(&content);

        assert_eq!(chunks.len(), 2);
        assert_eq!((chunks[0].0, chunks[0].1), (3, 3));
        assert_eq!((chunks[1].0, chunks[1].1), (3, 3));
        assert!(chunks[0].2.chars().count() <= MAX_CHUNK_CHARS);
        assert!(chunks[0].2.chars().count() > chunks[1].2.chars().count());
    }

    #[tokio::test]
    async fn search_ranks_relevant_chapter_and_returns_its_source_location() {
        let project_path =
            std::env::temp_dir().join(format!("novel-search-{}", uuid::Uuid::new_v4()));
        let volume_path = project_path.join("chapters").join("Volume_1");
        fs::create_dir_all(&volume_path).expect("create test chapter directory");
        fs::write(
            volume_path.join("001.md"),
            "# 雨夜\n\n两个人在屋檐下谈论各自的旅途。\n",
        )
        .expect("write unrelated chapter");
        fs::write(
            volume_path.join("002.md"),
            "# 灯塔的暗门\n\n沈青把青铜钥匙藏入灯塔石缝，随后发现暗门。\n",
        )
        .expect("write relevant chapter");

        let results = search_novel_text(
            project_path
                .to_str()
                .expect("temporary path is valid")
                .to_string(),
            "沈青 青铜钥匙 灯塔 暗门".to_string(),
            Some(3),
        )
        .await
        .expect("search the novel");

        assert!(!results.is_empty());
        assert_eq!(results[0]["filename"], "002.md");
        assert_eq!(results[0]["volume"], "Volume_1");
        assert_eq!(results[0]["line_start"], 3);
        assert!(results[0]["excerpt"]
            .as_str()
            .unwrap_or_default()
            .contains("青铜钥匙"));

        let _ = fs::remove_dir_all(project_path);
    }

    #[tokio::test]
    async fn search_caps_repeated_chunks_per_chapter() {
        let project_path =
            std::env::temp_dir().join(format!("novel-search-top-k-{}", uuid::Uuid::new_v4()));
        let volume_path = project_path.join("chapters").join("Volume_1");
        fs::create_dir_all(&volume_path).expect("create test chapter directory");
        fs::write(
            volume_path.join("001.md"),
            "# 甲\n\n星核出现在第一处。\n\n星核出现在第二处。\n\n星核出现在第三处。\n",
        )
        .expect("write chapter with repeated matches");
        fs::write(volume_path.join("002.md"), "# 乙\n\n星核出现在另一章。\n")
            .expect("write second chapter");

        let results = search_novel_text(
            project_path.to_string_lossy().to_string(),
            "星核".to_string(),
            Some(3),
        )
        .await
        .expect("search repeated matches");
        let first_chapter_matches = results
            .iter()
            .filter(|result| result["filename"] == "001.md")
            .count();

        assert_eq!(first_chapter_matches, MAX_RESULTS_PER_CHAPTER);
        assert!(results.iter().any(|result| result["filename"] == "002.md"));

        let _ = fs::remove_dir_all(project_path);
    }

    #[tokio::test]
    async fn search_rebuilds_cached_index_after_chapter_changes() {
        let project_path =
            std::env::temp_dir().join(format!("novel-search-cache-{}", uuid::Uuid::new_v4()));
        let volume_path = project_path.join("chapters").join("Volume_1");
        fs::create_dir_all(&volume_path).expect("create test chapter directory");
        let chapter_path = volume_path.join("001.md");
        fs::write(&chapter_path, "# 初始\n\n这里没有目标词。\n").expect("write initial chapter");

        let initial_results = search_novel_text(
            project_path.to_string_lossy().to_string(),
            "星核新线索".to_string(),
            Some(3),
        )
        .await
        .expect("search initial chapter");
        assert!(initial_results.is_empty());

        fs::write(
            &chapter_path,
            "# 更新后的章节标题\n\n主角在古井底部发现了新的星核线索。\n",
        )
        .expect("update chapter content");
        let updated_results = search_novel_text(
            project_path.to_string_lossy().to_string(),
            "星核新线索".to_string(),
            Some(3),
        )
        .await
        .expect("search updated chapter");

        assert!(!updated_results.is_empty());
        assert_eq!(updated_results[0]["filename"], "001.md");

        let _ = fs::remove_dir_all(project_path);
    }
}
