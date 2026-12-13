//! A writing run fixes its reading horizon from the editor selection. Models
//! can choose queries, but they cannot widen that horizon via tool arguments.
use super::agent_context::{
    load_outline_data, normalize_match_text, sanitize_fs_name, summary_is_context_usable,
    ChapterContextRequest,
};
use super::chapter::{chapter_entries, ChapterEntry};
use super::knowledge::chapter_order_from_ref;
use super::outline::{OutlineData, OutlineNodeData};
use super::summaries::{read_summary_store, refresh_summary_store_freshness, TieredSummary};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct StoryScope {
    pub chapters: Vec<ChapterEntry>,
    pub entities: Vec<String>,
    pub events: Vec<String>,
    volume: String,
    current_index: Option<usize>,
    bound: bool,
    snapshots_only: bool,
    // A bare chapter name may refer to multiple volumes. Ambiguous aliases
    // are never resolved by taking the first file on disk.
    ranks: HashMap<String, Option<usize>>,
    visible: HashMap<String, HashSet<String>>,
}

impl StoryScope {
    pub fn allows(&self, volume: &str, filename: &str) -> bool {
        self.visible
            .get(volume)
            .is_some_and(|files| files.contains(filename))
    }

    pub fn is_bound(&self) -> bool {
        self.bound
    }

    pub fn chapter_rank(&self, reference: &str) -> Option<usize> {
        let reference = reference.trim().replace('\\', "/");
        let reference = reference.strip_prefix("chapters/").unwrap_or(&reference);
        let (volume, chapter) = reference
            .split_once('/')
            .or_else(|| reference.split_once(" - "))
            .map_or(("", reference), |(v, c)| (v.trim(), c.trim()));
        let key = alias(volume, chapter);
        if let Some(rank) = self.ranks.get(&key) {
            return *rank;
        }
        // Older projects may keep the snapshot even when the original
        // chapter was never exported. Only trust numbered, earlier references.
        if self.snapshots_only && !volume.is_empty() && sanitize_fs_name(volume) == self.volume {
            let number = ordinal(chapter)?;
            if number > 0 && number < self.current_index? {
                return Some(number);
            }
        }
        None
    }

    fn summary_in_range(&self, summary: &TieredSummary) -> bool {
        let volume = sanitize_fs_name(&summary.volume);
        if volume == self.volume {
            if self
                .current_index
                .is_none_or(|index| summary.end_chapter >= index)
            {
                return false;
            }
        } else if !self.visible.contains_key(&volume) {
            return false;
        }
        let has_sources = !summary.source_refs.is_empty() || !summary.sub_summary_ids.is_empty();
        if !has_sources {
            let upper_bound = if volume == self.volume {
                self.current_index.map(|n| n.saturating_sub(1))
            } else {
                None
            }
            .or_else(|| self.visible.get(&volume).map(HashSet::len))
            .unwrap_or(0);
            return summary.end_chapter > 0 && summary.end_chapter <= upper_bound;
        }
        summary
            .source_refs
            .iter()
            .all(|source| source.starts_with("summary:") || self.chapter_rank(source).is_some())
    }

    pub fn summaries(&self, project_path: &str) -> Vec<TieredSummary> {
        let mut store = read_summary_store(project_path);
        // Refresh reads source files. Suppress out-of-scope sources before
        // freshness checks, then require every dependency to survive as well.
        store
            .summaries
            .retain(|summary| self.summary_in_range(summary));
        refresh_summary_store_freshness(project_path, &mut store);
        let mut summaries = store.summaries;
        summaries.retain(summary_is_context_usable);
        // Only promote a parent after every child is known to be readable.
        // Missing references and cycles cannot promote themselves.
        let mut allowed = HashSet::new();
        loop {
            let before = allowed.len();
            for summary in &summaries {
                let children = summary.sub_summary_ids.iter().map(String::as_str).chain(
                    summary
                        .source_refs
                        .iter()
                        .filter_map(|r| r.strip_prefix("summary:")),
                );
                if children.into_iter().all(|id| allowed.contains(id)) {
                    allowed.insert(summary.id.clone());
                }
            }
            if allowed.len() == before {
                break;
            }
        }
        summaries.retain(|s| allowed.contains(&s.id));
        summaries
    }
}

fn alias(volume: &str, chapter: &str) -> String {
    format!(
        "{}/{}",
        sanitize_fs_name(volume),
        normalize_match_text(chapter)
    )
}

// A title can contain years and other numbers. Parse the leading ordinal
// only, including the volume_1, 卷一, 第十章 and 001.md legacy conventions.
fn ordinal(text: &str) -> Option<usize> {
    let lower = text.trim().trim_end_matches(".md").to_ascii_lowercase();
    let rest = ["第", "卷", "章", "chapter", "volume", "vol"]
        .into_iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .map(|s| s.trim_start_matches([' ', '_', '-']))
        .unwrap_or(&lower);
    let number: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if !number.is_empty() {
        return number.parse().ok();
    }
    if rest == lower {
        return None;
    }
    let number: String = rest
        .chars()
        .take_while(|ch| "零〇一二两三四五六七八九十百千".contains(*ch))
        .collect();
    chapter_order_from_ref(&number).and_then(|value| usize::try_from(value).ok())
}

fn chapter_number(chapter: &ChapterEntry) -> Option<usize> {
    ordinal(&chapter.filename).or_else(|| ordinal(&chapter.title))
}

pub(super) fn legacy_order(
    chapter: &ChapterEntry,
) -> (Option<usize>, String, Option<usize>, String) {
    (
        ordinal(&chapter.volume),
        chapter.volume.clone(),
        chapter_number(chapter),
        chapter.filename.clone(),
    )
}

pub fn writing_scope(project_path: &str, request: &ChapterContextRequest) -> StoryScope {
    let outline = load_outline_data(project_path);
    scope_from_chapters(chapter_entries(project_path), request, outline.as_ref())
}

// A conflicting alias is ambiguous even if only one of the candidates is
// visible. Otherwise an unqualified future reference could inherit an old rank.
type Positions = HashMap<String, Option<usize>>;

fn register(map: &mut Positions, key: String, position: Option<usize>) {
    map.entry(key)
        .and_modify(|old| {
            if *old != position {
                *old = None;
            }
        })
        .or_insert(position);
}

fn outline_positions(volume: &OutlineNodeData) -> Positions {
    let mut positions = Positions::new();
    for (index, node) in volume.children.iter().enumerate() {
        for name in [&node.title, &node.id] {
            if !name.trim().is_empty() {
                register(&mut positions, normalize_match_text(name), Some(index + 1));
            }
        }
    }
    positions
}

// A conflicting heading and filename cannot establish a chapter's position.
// Distinguish that case from an entirely new chapter without a file.
fn resolve(positions: &Positions, filename: &str, title: &str) -> Result<Option<usize>, ()> {
    let mut resolved = None;
    for label in [filename, title] {
        if let Some(position) = positions.get(&normalize_match_text(label)) {
            if position.is_none() || (resolved.is_some() && resolved != *position) {
                return Err(());
            }
            resolved = *position;
        }
    }
    Ok(resolved)
}

/// Collect the exact arc by ordinal. Taking a slice of the sorted disk
/// directory would shift later chapters into gaps left by unsaved chapters.
pub(super) fn arc_chapters(
    project_path: &str,
    volume: &str,
    start: usize,
    end: usize,
) -> Result<Vec<ChapterEntry>, String> {
    if start == 0 || end < start {
        return Err("章节范围无效".into());
    }
    let folder = sanitize_fs_name(volume);
    let outline = load_outline_data(project_path);
    let request = ChapterContextRequest {
        volume_title: Some(volume.to_owned()),
        volume_folder: Some(folder.clone()),
        chapter_index: end.checked_add(1),
        ..Default::default()
    };
    let scope = scope_from_chapters(chapter_entries(project_path), &request, outline.as_ref());
    let positions = outline
        .as_ref()
        .and_then(|book| {
            book.volumes
                .iter()
                .find(|v| sanitize_fs_name(&v.title) == folder)
        })
        .filter(|v| !v.children.is_empty())
        .map(outline_positions);
    let selected: Vec<_> = scope
        .chapters
        .into_iter()
        .filter(|c| c.volume == folder)
        .filter_map(|c| {
            let index = match &positions {
                Some(names) => resolve(names, &c.filename, &c.title).ok().flatten(),
                None => chapter_number(&c),
            }?;
            (start..=end).contains(&index).then_some((index, c))
        })
        .collect();
    if selected.len() != end - start + 1
        || selected
            .iter()
            .enumerate()
            .any(|(offset, (n, _))| *n != start + offset)
    {
        return Err("摘要范围内有未保存、重名或无法定位的章节，请核对大纲和正文。".into());
    }
    Ok(selected.into_iter().map(|(_, chapter)| chapter).collect())
}

fn legacy_target(
    chapters: &[ChapterEntry],
    folder: &str,
    request: &ChapterContextRequest,
) -> Option<usize> {
    let filename = request.chapter_filename.as_deref().unwrap_or_default();
    let title = request.chapter_title.as_deref().unwrap_or_default();
    let mut files = Positions::new();
    for (index, chapter) in chapters
        .iter()
        .enumerate()
        .filter(|(_, ch)| ch.volume == folder)
    {
        for name in [&chapter.filename, &chapter.title] {
            register(&mut files, normalize_match_text(name), Some(index));
        }
    }
    let target = resolve(&files, filename, title).ok()?.or_else(|| {
        request
            .chapter_id
            .as_ref()
            .and_then(|id| files.get(&normalize_match_text(id)).copied().flatten())
    });
    // An actual target file may have a local number while its title uses
    // whole-book numbering. A missing chapter has no reliable array offset.
    target
        .and_then(|index| chapter_number(&chapters[index]))
        .or_else(|| ordinal(filename))
        .or_else(|| ordinal(title))
        .or_else(|| request.chapter_index.filter(|idx| *idx > 0))
}

pub(super) fn scope_from_chapters(
    chapters: Vec<ChapterEntry>,
    request: &ChapterContextRequest,
    outline: Option<&OutlineData>,
) -> StoryScope {
    let title = request.volume_title.as_deref().unwrap_or_default().trim();
    let mut folder = request
        .volume_folder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| sanitize_fs_name(title));
    let outline = outline.filter(|book| !book.volumes.is_empty());
    if folder.is_empty() {
        match outline {
            Some(book) if book.volumes.len() == 1 => {
                folder = sanitize_fs_name(&book.volumes[0].title)
            }
            None => {
                if let Some(first) = chapters.first() {
                    if chapters.iter().all(|ch| ch.volume == first.volume) {
                        folder = first.volume.clone();
                    }
                }
            }
            _ => {}
        }
    }
    let chapter_title = request.chapter_title.as_deref().unwrap_or_default();
    let mut scope = StoryScope {
        entities: request.involved_characters.clone(),
        volume: folder.clone(),
        bound: request.chapter_index.is_some()
            || !chapter_title.is_empty()
            || request.chapter_filename.is_some()
            || request.chapter_id.is_some()
            || !title.is_empty()
            || request.volume_folder.is_some(),
        ..Default::default()
    };
    if !scope.bound || folder.is_empty() {
        return scope;
    }
    let mut volumes = Positions::new();
    let mut positions = Vec::new();
    let target_volume = if let Some(book) = outline {
        for (index, volume) in book.volumes.iter().enumerate() {
            register(&mut volumes, sanitize_fs_name(&volume.title), Some(index));
            positions.push(outline_positions(volume));
        }
        let Some(&Some(index)) = volumes.get(&folder) else {
            return scope;
        };
        if !title.is_empty()
            && volumes
                .get(&sanitize_fs_name(title))
                .is_some_and(|v| *v != Some(index))
        {
            return scope;
        }
        let children = &book.volumes[index].children;
        if !children.is_empty() {
            let by_id = request
                .chapter_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .and_then(|id| {
                    positions[index]
                        .get(&normalize_match_text(id))
                        .copied()
                        .flatten()
                });
            let by_label = resolve(
                &positions[index],
                request.chapter_filename.as_deref().unwrap_or_default(),
                chapter_title,
            );
            let current = by_id.or_else(|| by_label.ok().flatten());
            if let Some(node) = current.and_then(|idx| children.get(idx - 1)) {
                scope.events = node.key_events.clone();
                for name in &node.characters_involved {
                    if !scope.entities.contains(name) {
                        scope.entities.push(name.clone());
                    }
                }
            }
            scope.current_index = current.or_else(|| {
                by_label.ok().and_then(|_| {
                    request
                        .chapter_index
                        .filter(|idx| (1..=children.len() + 1).contains(idx))
                })
            });
        }
        index
    } else {
        ordinal(&folder).unwrap_or_default()
    };

    // Empty outlines and legacy projects have no explicit chapter sequence.
    // Never infer chronology from lexicographic order or the number of files.
    if positions.get(target_volume).is_none_or(Positions::is_empty) {
        scope.current_index = legacy_target(&chapters, &folder, request);
        scope.snapshots_only = chapters.is_empty();
    }

    // A new chapter does not have a file yet. Its title (and any known
    // future title) must still make a bare reference to an older namesake
    // ambiguous. Qualified earlier references keep their original rank.
    for label in [
        request.chapter_title.as_ref(),
        request.chapter_filename.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        register(&mut scope.ranks, alias("", label), None);
    }
    for (v, names) in positions.iter().enumerate().skip(target_volume) {
        for (key, index) in names {
            if v != target_volume
                || !index
                    .zip(scope.current_index)
                    .is_some_and(|(n, target)| n < target)
            {
                register(&mut scope.ranks, format!("/{key}"), None);
            }
        }
    }
    let mut ranked = Vec::new();
    for chapter in chapters {
        let volume = if outline.is_some() {
            volumes.get(&chapter.volume).copied().flatten()
        } else if chapter.volume == folder {
            Some(target_volume)
        } else {
            ordinal(&chapter.volume).filter(|n| *n < target_volume)
        };
        let number = match volume.and_then(|index| positions.get(index)) {
            Some(names) if !names.is_empty() => resolve(names, &chapter.filename, &chapter.title)
                .ok()
                .flatten(),
            _ => chapter_number(&chapter),
        };
        let prior = volume.is_some_and(|v| {
            v < target_volume
                || (v == target_volume
                    && number
                        .zip(scope.current_index)
                        .is_some_and(|(n, target)| n < target))
        });
        if prior {
            ranked.push((volume, number, chapter));
        } else {
            scope.register_chapter(&chapter, None);
        }
    }
    ranked.sort_by(|(v1, n1, a), (v2, n2, b)| {
        (v1, &a.volume, n1, &a.filename).cmp(&(v2, &b.volume, n2, &b.filename))
    });
    for (_, _, chapter) in ranked {
        scope.register_chapter(&chapter, Some(scope.chapters.len() + 1));
        scope
            .visible
            .entry(chapter.volume.clone())
            .or_default()
            .insert(chapter.filename.clone());
        scope.chapters.push(chapter);
    }
    scope
}

impl StoryScope {
    fn register_chapter(&mut self, chapter: &ChapterEntry, rank: Option<usize>) {
        for name in [&chapter.title, &chapter.filename] {
            register(&mut self.ranks, alias(&chapter.volume, name), rank);
            register(&mut self.ranks, alias("", name), rank);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chapter(volume: &str, filename: &str, title: &str) -> ChapterEntry {
        ChapterEntry {
            volume: volume.into(),
            filename: filename.into(),
            title: title.into(),
        }
    }

    fn request(volume: &str, index: usize) -> ChapterContextRequest {
        ChapterContextRequest {
            volume_folder: Some(volume.into()),
            chapter_index: Some(index),
            ..Default::default()
        }
    }

    fn outline() -> OutlineData {
        serde_json::from_value(json!({"title":"雾港","volumes":[
            {"id":"a","title":"卷10","level":1},
            {"id":"b","title":"卷1","level":1,"children":[
                {"id":"past","level":2,"title":"第十章"},
                {"id":"here","level":2,"title":"第五章","key_events":["寻人"],"characters_involved":["沈青"]},
                {"id":"later","level":2,"title":"第一章"}
            ]},
            {"id":"c","title":"卷2","level":1}
        ]})).unwrap()
    }

    #[test]
    fn outline_wins_over_file_numbers_and_stale_index_when_inserting_a_missing_chapter() {
        let files = vec![
            chapter("卷1", "001.md", "第一章"),
            chapter("卷2", "001.md", "第一章"),
            chapter("卷10", "001.md", "第一章"),
            chapter("卷1", "010.md", "第十章"),
            chapter("卷1", "later.md", "第十章"), // conflicting file ID and title
            chapter("卷1", "其他.md", "不在大纲"),
        ];
        let mut req = request("卷1", 3);
        req.chapter_id = Some("here".into());
        let scope = scope_from_chapters(files, &req, Some(&outline()));
        assert_eq!(scope.chapters.len(), 2);
        assert_eq!(scope.chapter_rank("卷10 - 第一章"), Some(1));
        assert_eq!(scope.chapter_rank(r"chapters\卷1\010.md"), Some(2));
        assert_eq!(scope.chapter_rank("001.md"), None);
        assert_eq!(scope.chapter_rank("第一章"), None);
        assert_eq!(scope.chapter_rank("卷1/第一章"), None);
        assert_eq!(scope.events, ["寻人"]);
        assert_eq!(scope.entities, ["沈青"]);
        assert!(!scope.allows("卷1", "later.md"));
    }

    #[test]
    fn a_new_volume_with_no_files_bridges_only_the_preceding_outline_volume() {
        let files = vec![
            chapter("卷2", "001.md", "新章"),
            chapter("卷10", "002.md", "旧章"),
        ];
        let scope = scope_from_chapters(files, &request("卷1", 1), Some(&outline()));
        assert_eq!(scope.chapters.len(), 1);
        assert!(scope.allows("卷10", "002.md"));
    }

    #[test]
    fn unsaved_namesakes_do_not_inherit_prior_volume_memory() {
        let files = vec![
            chapter("卷10", "005.md", "第五章"),
            chapter("卷10", "001.md", "第一章"),
        ];
        let mut req = request("卷1", 2);
        req.chapter_filename = Some("005.md".into());
        let scope = scope_from_chapters(files, &req, Some(&outline()));
        assert_eq!(scope.chapter_rank("卷10/005.md"), Some(2));
        assert_eq!(scope.chapter_rank("卷10 - 第一章"), Some(1));
        for name in ["005.md", "第五章", "第一章"] {
            assert_eq!(scope.chapter_rank(name), None);
        }
    }

    #[test]
    fn legacy_insertion_uses_strict_numbering_and_ignores_unordered_files() {
        let files = vec![
            chapter("卷1", "001.md", "第一章"),
            chapter("卷2", "章外.md", "无法定位"),
            chapter("卷2", "010_旧历1年.md", "第十章"),
            chapter("卷2", "001_旧历9年.md", "第一章"),
            chapter("卷10", "001.md", "第一章"),
        ];
        let scope = scope_from_chapters(files.clone(), &request("卷2", 2), None);
        assert_eq!(scope.chapters.len(), 2);
        assert_eq!(scope.chapter_rank("卷1 - 第一章"), Some(1));
        assert_eq!(scope.chapter_rank("卷2 - 第一章"), Some(2));
        assert_eq!(scope.chapter_rank("第一章"), None);
        let first = scope_from_chapters(files, &request("卷1", 1), None);
        assert!(first.chapters.is_empty());
        assert_eq!(ordinal("volume_12 梦回1984"), Some(12));
        assert_eq!(ordinal("第十一卷 过去"), Some(11));
        assert_eq!(ordinal("Chapter-09 part 2.md"), Some(9));
    }

    #[test]
    fn unknown_or_ambiguous_targets_never_grant_access_to_the_rest_of_a_volume() {
        let files = vec![
            chapter("卷1", "001.md", "第一章"),
            chapter("卷1", "002.md", "同名"),
            chapter("卷1", "003.md", "同名"),
        ];
        for title in ["同名", "未定位"] {
            let req = ChapterContextRequest {
                volume_title: Some("卷1".into()),
                chapter_title: Some(title.into()),
                ..Default::default()
            };
            let scope = scope_from_chapters(files.clone(), &req, None);
            assert!(scope.is_bound());
            assert!(scope.chapters.is_empty());
        }
        for volume in ["无此卷", "卷1"] {
            let scope = scope_from_chapters(files.clone(), &request(volume, 99), Some(&outline()));
            assert!(scope.chapters.is_empty());
        }
        let mut duplicate = outline();
        duplicate.volumes.push(duplicate.volumes[1].clone());
        let scope = scope_from_chapters(files, &request("卷1", 2), Some(&duplicate));
        assert!(scope.chapters.is_empty());
    }

    #[test]
    fn legacy_snapshots_require_an_earlier_number_and_a_matching_volume() {
        let scope = scope_from_chapters(vec![], &request("卷1", 3), None);
        assert_eq!(scope.chapter_rank("卷1 - 第二章"), Some(2));
        for reference in [
            "卷10 - 第二章",
            "卷1 - 第三章",
            "卷1 - 第四章",
            "卷1 - 番外",
            "第二章",
        ] {
            assert_eq!(scope.chapter_rank(reference), None);
        }
    }
}
