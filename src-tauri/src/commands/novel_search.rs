use super::story_scope::StoryScope;
use super::summaries::stable_summary_hash;
use serde::Serialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

mod vectors;
use vectors::WordVectors;

const MAX_CHUNK_CHARS: usize = 700;
const CHUNK_OVERLAP_CHARS: usize = 100;
const DEFAULT_RESULT_LIMIT: usize = 8;
const MAX_RESULT_LIMIT: usize = 12;
const MAX_CACHED_PROJECTS: usize = if cfg!(mobile) { 1 } else { 2 };
const MAX_RESULTS_PER_CHAPTER: usize = 2;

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
    fn refresh(
        &mut self,
        root: &Path,
        scope: Option<&StoryScope>,
    ) -> Result<Vec<Arc<IndexedChapter>>, String> {
        let mut paths = Vec::new();
        let directory = root.join("chapters");
        collect_chapter_paths(&directory, &mut paths, 0)?;
        paths.sort();
        if self.vectors.refresh(root)? {
            // A change of coordinate space invalidates all existing projections.
            self.chapters.clear();
        }
        self.chapters
            .retain(|path, _| paths.binary_search(path).is_ok());
        let mut visible = Vec::new();
        for path in paths {
            let volume = path
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy();
            let filename = path.file_name().unwrap_or_default().to_string_lossy();
            // Scoped chapters always live in a volume. A legacy root-level
            // file cannot masquerade as a file in the volume named "chapters".
            if scope.is_some_and(|scope| {
                path.parent() == Some(directory.as_path()) || !scope.allows(&volume, &filename)
            }) {
                continue;
            }
            // File size and modification time can both survive a same-length
            // overwrite on mobile filesystems. Hash before reusing postings.
            let content = fs::read_to_string(&path)
                .map_err(|error| format!("读取章节失败 {volume}/{filename}: {error}"))?;
            let source_hash = stable_summary_hash(&content);
            if let Some(chapter) = self
                .chapters
                .get(&path)
                .filter(|ch| ch.source_hash == source_hash)
            {
                visible.push(chapter.clone());
                continue;
            }
            let chapter = Arc::new(IndexedChapter::build(
                volume.into_owned(),
                filename.into_owned(),
                source_hash,
                &content,
                &self.vectors,
            ));
            self.chapters.insert(path, chapter.clone());
            visible.push(chapter);
        }
        Ok(visible)
    }
}

impl IndexedChapter {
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
    let (chapters, embedding) = {
        let mut index = project
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let chapters = index.refresh(root, scope)?;
        (chapters, index.vectors.project(&query))
    };
    // Compute document frequencies for query terms only, from the visible
    // snapshot. Future chapters must not affect even the ranking of earlier ones.
    let mut frequencies = vec![0usize; terms.len()];
    let mut count = 0;
    let mut total_length = 0;
    for document in chapters.iter().flat_map(|chapter| &chapter.documents) {
        count += 1;
        total_length += document.term_count;
        for (term, frequency) in terms.iter().zip(&mut frequencies) {
            if document.frequency(term) > 0 {
                *frequency += 1;
            }
        }
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let average_length = (total_length as f64 / count as f64).max(1.0);
    let weighted_terms: Vec<_> = terms
        .iter()
        .zip(frequencies)
        .map(|(term, frequency)| {
            let idf = ((count as f64 + 1.0) / (frequency as f64 + 0.5)).ln();
            (term.as_str(), idf)
        })
        .collect();

    let entities = normalized_hints(scope.map(|scope| &scope.entities));
    let events = normalized_hints(scope.map(|scope| &scope.events));
    let phrase_query = query.chars().nth(1).is_some();
    // A Chinese request for foreign lettering may share no lexical terms
    // with the inscription. Surface script matches as candidates only.
    let latin_requested = scope.is_some() && requests_latin_text(&query);
    let mut scored = Vec::new();
    for chapter in &chapters {
        for (index, document) in chapter.documents.iter().enumerate() {
            let mut score = bm25_score(document, &weighted_terms, average_length);
            if index == 0 {
                for term in &terms {
                    if chapter.title_terms.contains(term) {
                        score += 1.5;
                    }
                }
                if chapter.title.to_lowercase().contains(&query) {
                    score += 3.0;
                }
            }
            let mut channels = Vec::new();
            if score > 0.0 {
                channels.push("bm25");
            }
            if let Some(similarity) = vectors::similarity(&embedding, &document.embedding) {
                score += 4.0 * similarity;
                channels.push("vector");
            }
            if latin_requested && has_latin_word(&document.excerpt) {
                score += 3.0;
                channels.push("latin_script");
            }
            if score == 0.0 {
                continue;
            }
            let text = document.excerpt.to_lowercase();
            if phrase_query && text.contains(&query) {
                score += 1.5;
            }
            // Entity and event references are tie-breakers for the requested
            // evidence. A common protagonist alone cannot answer an unrelated query.
            if entities.iter().any(|hint| text.contains(hint)) {
                score += 2.0;
                channels.push("entity");
            }
            if events.iter().any(|hint| text.contains(hint)) {
                score += 3.0;
                channels.push("event");
            }
            scored.push(NovelSearchHit {
                volume: &chapter.volume,
                filename: &chapter.filename,
                title: &chapter.title,
                source_hash: &chapter.source_hash,
                line_start: document.line_start,
                line_end: document.line_end,
                score,
                channels,
                excerpt: &document.excerpt,
            });
        }
    }

    scored.sort_by(|left, right| {
        right
            .score
            .total_cmp(&left.score)
            .then_with(|| left.volume.cmp(right.volume))
            .then_with(|| left.filename.cmp(right.filename))
            .then_with(|| left.line_start.cmp(&right.line_start))
    });

    let result_limit = requested_limit
        .unwrap_or(DEFAULT_RESULT_LIMIT)
        .clamp(1, MAX_RESULT_LIMIT);
    let mut results = Vec::new();
    let mut selected_ranges: HashMap<(&str, &str), Vec<(usize, usize)>> = HashMap::new();
    for hit in scored {
        let ranges = selected_ranges
            .entry((hit.volume, hit.filename))
            .or_default();
        if ranges.len() >= MAX_RESULTS_PER_CHAPTER
            || ranges.iter().any(|(start, end)| {
                let overlap_start = (*start).max(hit.line_start);
                let overlap_end = (*end).min(hit.line_end);
                if overlap_start > overlap_end {
                    return false;
                }
                let overlap = overlap_end - overlap_start + 1;
                let shorter_range = (end - start + 1).min(hit.line_end - hit.line_start + 1);
                overlap * 2 >= shorter_range
            })
        {
            continue;
        }
        ranges.push((hit.line_start, hit.line_end));
        results.push(
            serde_json::to_value(hit)
                .map_err(|error| format!("序列化章节检索结果失败: {error}"))?,
        );
        if results.len() >= result_limit {
            break;
        }
    }
    Ok(results)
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

fn bm25_score(document: &SearchDocument, terms: &[(&str, f64)], average_length: f64) -> f64 {
    let normalization = 1.2 * (0.25 + 0.75 * document.term_count as f64 / average_length);
    terms
        .iter()
        .map(|(term, idf)| {
            let frequency = document.frequency(term) as f64;
            idf * frequency * 2.2 / (frequency + normalization)
        })
        .sum()
}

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

    #[test]
    fn refresh_reuses_unmodified_chapters_and_detects_same_length_edits_and_deletion() {
        let book = TestBook::new();
        book.write("001.md", "海泪");
        book.write("002.md", "雪夜");
        let mut index = NovelIndex::default();
        let initial = index.refresh(&book.root, None).unwrap();
        book.write("001.md", "鲛珠");
        book.write("003.md", "烛火");
        let changed = index.refresh(&book.root, None).unwrap();
        assert_eq!(changed.len(), 3);
        assert!(!Arc::ptr_eq(&initial[0], &changed[0]));
        assert!(Arc::ptr_eq(&initial[1], &changed[1]));
        assert_eq!(initial[0].documents[0].excerpt, "海泪");
        assert_eq!(changed[0].documents[0].excerpt, "鲛珠");
        fs::remove_file(book.volume.join("002.md")).unwrap();
        assert_eq!(index.refresh(&book.root, None).unwrap().len(), 2);
        assert_eq!(index.chapters.len(), 2);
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
