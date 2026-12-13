use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

const MAX_CHUNK_CHARS: usize = 700;
const CHUNK_OVERLAP_CHARS: usize = 100;
const DEFAULT_RESULT_LIMIT: usize = 8;
const MAX_RESULT_LIMIT: usize = 12;
const MAX_CACHED_PROJECTS: usize = 2;
const MAX_RESULTS_PER_CHAPTER: usize = 2;

static NOVEL_INDEX_CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedNovelIndex>>> = OnceLock::new();

#[derive(Clone, Debug)]
struct SearchDocument {
    volume: String,
    filename: String,
    title: String,
    title_terms: Arc<HashSet<String>>,
    is_first_chunk: bool,
    line_start: usize,
    line_end: usize,
    excerpt: String,
    term_frequencies: HashMap<String, usize>,
    term_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileFingerprint {
    path: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
struct CachedNovelIndex {
    files: Vec<FileFingerprint>,
    documents: Vec<SearchDocument>,
    average_document_length: f64,
    document_frequencies: HashMap<String, f64>,
}

#[derive(Serialize)]
struct NovelSearchHit {
    volume: String,
    filename: String,
    title: String,
    line_start: usize,
    line_end: usize,
    score: f64,
    excerpt: String,
}

pub async fn search_novel_text(
    project_path: String,
    query: String,
    requested_limit: Option<usize>,
) -> Result<Vec<serde_json::Value>, String> {
    tokio::task::spawn_blocking(move || {
        search_novel_text_sync(&project_path, &query, requested_limit)
    })
    .await
    .map_err(|error| format!("章节检索任务失败: {error}"))?
}

fn search_novel_text_sync(
    project_path: &str,
    query: &str,
    requested_limit: Option<usize>,
) -> Result<Vec<serde_json::Value>, String> {
    let query_terms = tokenize(query);
    if query_terms.is_empty() {
        return Ok(Vec::new());
    }

    let mut chapter_paths = Vec::new();
    collect_chapter_paths(
        &Path::new(project_path).join("chapters"),
        &mut chapter_paths,
        0,
    )?;
    chapter_paths.sort();

    let result_limit = requested_limit
        .unwrap_or(DEFAULT_RESULT_LIMIT)
        .clamp(1, MAX_RESULT_LIMIT);
    let project_root = PathBuf::from(project_path);
    let fingerprints = chapter_paths
        .iter()
        .filter_map(|path| {
            let metadata = fs::metadata(path).ok()?;
            Some(FileFingerprint {
                path: path.clone(),
                length: metadata.len(),
                modified: metadata.modified().ok(),
            })
        })
        .collect::<Vec<_>>();
    let cache = NOVEL_INDEX_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let needs_rebuild = cache
        .get(&project_root)
        .map_or(true, |index| index.files != fingerprints);
    if needs_rebuild {
        let index = build_novel_index(&chapter_paths, fingerprints);
        if cache.len() >= MAX_CACHED_PROJECTS && !cache.contains_key(&project_root) {
            cache.clear();
        }
        cache.insert(project_root.clone(), index);
    }
    let index = cache
        .get(&project_root)
        .expect("novel index is inserted before it is read");
    let document_count = index.documents.len() as f64;
    if document_count == 0.0 {
        return Ok(Vec::new());
    }
    let unique_query_terms = query_terms.iter().cloned().collect::<HashSet<_>>();
    let normalized_query = query.to_lowercase();

    let mut scored = index
        .documents
        .iter()
        .filter_map(|document| {
            let score = bm25_score(
                document,
                &unique_query_terms,
                document_count,
                index.average_document_length,
                &index.document_frequencies,
                &normalized_query,
            );
            (score > 0.0).then_some((score, document))
        })
        .collect::<Vec<_>>();

    scored.sort_by(|(left_score, left), (right_score, right)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| left.volume.cmp(&right.volume))
            .then_with(|| left.filename.cmp(&right.filename))
            .then_with(|| left.line_start.cmp(&right.line_start))
    });

    let mut results = Vec::new();
    let mut selected_ranges: HashMap<(String, String), Vec<(usize, usize)>> = HashMap::new();
    for (score, document) in scored {
        let chapter_key = (document.volume.clone(), document.filename.clone());
        let ranges = selected_ranges.entry(chapter_key).or_default();
        if ranges.len() >= MAX_RESULTS_PER_CHAPTER
            || ranges.iter().any(|(start, end)| {
                let overlap_start = (*start).max(document.line_start);
                let overlap_end = (*end).min(document.line_end);
                if overlap_start > overlap_end {
                    return false;
                }
                let overlap = overlap_end - overlap_start + 1;
                let shorter_range =
                    (end - start + 1).min(document.line_end - document.line_start + 1);
                overlap * 2 >= shorter_range
            })
        {
            continue;
        }
        ranges.push((document.line_start, document.line_end));
        results.push(
            serde_json::to_value(NovelSearchHit {
                volume: document.volume.clone(),
                filename: document.filename.clone(),
                title: document.title.clone(),
                line_start: document.line_start,
                line_end: document.line_end,
                score,
                excerpt: document.excerpt.clone(),
            })
            .map_err(|error| format!("序列化章节检索结果失败: {error}"))?,
        );
        if results.len() >= result_limit {
            break;
        }
    }
    Ok(results)
}

fn build_novel_index(chapter_paths: &[PathBuf], files: Vec<FileFingerprint>) -> CachedNovelIndex {
    let mut documents = Vec::new();
    for chapter_path in chapter_paths {
        let Ok(content) = fs::read_to_string(chapter_path) else {
            continue;
        };
        let volume = chapter_path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let filename = chapter_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let title = content
            .lines()
            .next()
            .map(|line| line.trim_start_matches('#').trim().to_string())
            .filter(|line| !line.is_empty())
            .unwrap_or_else(|| filename.trim_end_matches(".md").to_string());
        let title_terms = Arc::new(tokenize(&title).into_iter().collect::<HashSet<_>>());

        for (chunk_index, (line_start, line_end, excerpt)) in
            chapter_chunks(&content).into_iter().enumerate()
        {
            let terms = tokenize(&excerpt);
            let mut term_frequencies = HashMap::new();
            for term in &terms {
                *term_frequencies.entry(term.clone()).or_insert(0) += 1;
            }
            documents.push(SearchDocument {
                volume: volume.clone(),
                filename: filename.clone(),
                title: title.clone(),
                title_terms: title_terms.clone(),
                is_first_chunk: chunk_index == 0,
                line_start,
                line_end,
                excerpt,
                term_frequencies,
                term_count: terms.len(),
            });
        }
    }

    let document_count = documents.len() as f64;
    let average_document_length = documents
        .iter()
        .map(|document| document.term_count)
        .sum::<usize>() as f64
        / document_count.max(1.0);
    let mut document_frequencies = HashMap::new();
    for document in &documents {
        for term in document.term_frequencies.keys() {
            *document_frequencies.entry(term.clone()).or_insert(0.0) += 1.0;
        }
    }

    CachedNovelIndex {
        files,
        documents,
        average_document_length,
        document_frequencies,
    }
}

fn collect_chapter_paths(
    directory: &Path,
    results: &mut Vec<PathBuf>,
    depth: usize,
) -> Result<(), String> {
    if !directory.exists() {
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

fn bm25_score(
    document: &SearchDocument,
    query_terms: &HashSet<String>,
    document_count: f64,
    average_document_length: f64,
    document_frequencies: &HashMap<String, f64>,
    normalized_query: &str,
) -> f64 {
    let length = document.term_count as f64;
    let length_normalization =
        1.2 * (1.0 - 0.75 + 0.75 * length / average_document_length.max(1.0));
    let mut score = 0.0;

    for term in query_terms {
        if document.is_first_chunk && document.title_terms.contains(term) {
            score += 1.5;
        }
        let Some(&frequency) = document.term_frequencies.get(term) else {
            continue;
        };
        let document_frequency = document_frequencies.get(term).copied().unwrap_or(0.0);
        let inverse_frequency =
            ((document_count - document_frequency + 0.5) / (document_frequency + 0.5) + 1.0).ln();
        score +=
            inverse_frequency * frequency as f64 * 2.2 / (frequency as f64 + length_normalization);
    }

    let normalized_title = document.title.to_lowercase();
    let normalized_excerpt = document.excerpt.to_lowercase();
    if document.is_first_chunk
        && !normalized_query.is_empty()
        && normalized_title.contains(normalized_query)
    {
        score += 3.0;
    }
    if normalized_query.chars().count() >= 2 && normalized_excerpt.contains(normalized_query) {
        score += 1.5;
    }
    score
}

fn tokenize(text: &str) -> Vec<String> {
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
        terms.extend(current.iter().map(char::to_string));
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

    #[test]
    fn tokenizer_matches_chinese_bigrams_and_english_words() {
        let terms = tokenize("林默找到星核，Nova waits");

        assert!(terms.contains(&"林默".to_string()));
        assert!(terms.contains(&"找到".to_string()));
        assert!(terms.contains(&"星核".to_string()));
        assert!(terms.contains(&"nova".to_string()));
        assert!(terms.contains(&"waits".to_string()));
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
