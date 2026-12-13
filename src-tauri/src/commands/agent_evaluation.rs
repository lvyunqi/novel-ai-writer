//! Repeatable writing regression suite. See scripts/AGENT_EVALUATION.md.
use std::{env, fs, path::PathBuf, time::Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use super::agent_context::{build_chapter_context_pack, ChapterContextRequest, WritingContext};
use super::chapter::save_chapter;
use super::character_state::{write_all_character_states, CharacterStateSnapshot};
use super::knowledge::write_knowledge_entries;
use super::novel_search::{search_novel_text, search_scoped};
use super::state_delta::apply_state_delta;
use super::story_memory::{is_active_thread, StoryMemory};
use super::story_scope::writing_scope;
use super::summaries::{stable_summary_hash, write_summary_store};
use super::write_quality::{analyze_write_quality, QualityContext};
use super::writing_tools::{search_with_recovery, SearchStatus, ToolReply, WritingTools};

const VOLUME: &str = "雾港";
const REWRITE: usize = 60;
const FUTURE_SECRET: &str = "钥匙里藏着父亲的密信";

// Query, canonical source, and verbatim evidence. Similar names and repeated
// objects in different chapters exercise ranking, not just keyword presence.
const QUESTIONS: &[(&str, usize, &str)] = &[
    ("沈青 青铜钥匙", 1, "沈青收到一把青铜钥匙，来历不明。"),
    ("沈清 银钥匙", 2, "沈清将银钥匙交给了掌柜。"),
    ("渡口 暗号 敲门", 3, "渡口的暗号是敲门三短一长。"),
    ("沈青 圆月 印章", 5, "沈青拾起刻着圆月的印章。"),
    ("铜符 缺口", 6, "铜符左侧多出一道月牙形的缺口。"),
    ("暗号 船笛", 9, "海上改用两声船笛作为暗号。"),
    ("守塔人 黑猫", 11, "守塔人养的黑猫总在子时出现。"),
    ("青铜钥匙 石缝", 13, "渔夫把另一把青铜钥匙藏在石缝。"),
    ("西港 失火 证人", 15, "西港失火那晚，唯一的证人是方姨。"),
    ("黑猫 纸条", 18, "一张蓝色纸条系在黑猫颈上。"),
    ("NOVA code", 19, "The code printed on the chart was Nova."),
    ("沈青 筑基 青锋剑", 22, "沈青筑基后领到了青锋剑。"),
    ("西港 渡口 换防", 26, "西港渡口的巡夜人提前换防。"),
    ("北门 守将 名字", 28, "北门守将的名字是顾停。"),
    ("东港 暗号 灯", 31, "东港的暗号改为一盏红灯。"),
    ("顾停 断桥 受伤", 33, "顾停在断桥受伤，右手再也不能握刀。"),
    ("蓝色纸条 水印", 36, "蓝色纸条上的水印来自县衙。"),
    ("铜符 真相 揭开", 40, "铜符的真相已揭开，它是渡船的凭证。"),
    ("青锋剑 典当", 44, "沈青将青锋剑典当给了方姨。"),
    ("沈青 灯塔 承诺", 51, "沈青承诺天亮前一定回到灯塔。"),
];

struct Book(PathBuf);

impl Book {
    fn new() -> Self {
        let book = Self(env::temp_dir().join(format!("novel-eval-{}", uuid::Uuid::new_v4())));
        let volume = book.0.join("chapters").join(VOLUME);
        fs::create_dir_all(&volume).unwrap();
        for chapter in 1..=80 {
            let body = match chapter {
                REWRITE => "目标章原稿不能进入历史证据。".to_owned(),
                61 => format!("沈青解开青铜钥匙的谜团，{FUTURE_SECRET}。"),
                // Deliberately attractive exact matches after the chapter boundary.
                62..=80 => format!("后文揭密，{}。", QUESTIONS[chapter - 62].0),
                59 => "沈青站在城北水闸，等到了交班的人。".to_owned(),
                _ => QUESTIONS
                    .iter()
                    .find(|(_, source, _)| *source == chapter)
                    .map(|(_, _, evidence)| evidence.to_string())
                    .unwrap_or_else(|| format!("雾港第{chapter}夜，船夫在渡口修补渔网。")),
            };
            fs::write(
                volume.join(format!("{chapter:03}.md")),
                format!("# 第{chapter}章\n\n{body}\n"),
            )
            .unwrap();
        }
        book
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for Book {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn chapter_request(chapter: usize) -> ChapterContextRequest {
    ChapterContextRequest {
        volume_title: Some(VOLUME.into()),
        volume_folder: Some(VOLUME.into()),
        chapter_title: Some(format!("第{chapter}章")),
        chapter_index: Some(chapter),
        chapter_filename: Some(format!("{chapter:03}.md")),
        max_previous_chapters: 4,
        include_summaries: true,
        ..Default::default()
    }
}

fn rate(numerator: usize, denominator: usize) -> Value {
    json!({
        "count": numerator,
        "total": denominator,
        "rate": (denominator > 0).then(|| numerator as f64 / denominator as f64),
    })
}

async fn retrieve(book: &Book, request: &ChapterContextRequest, query: &str) -> Vec<Value> {
    search_scoped(
        book.path().to_string(),
        query.to_string(),
        Some(5),
        writing_scope(book.path(), request),
    )
    .await
    .expect("read test novel")
}

async fn retrieval_checks(book: &Book, request: Option<&ChapterContextRequest>) -> Value {
    let mut misses = Vec::new();
    let mut leaks = Vec::new();
    let started = Instant::now();
    for &(query, chapter, evidence) in QUESTIONS {
        let hits = match request {
            Some(request) => retrieve(book, request, query).await,
            None => search_novel_text(book.path().into(), query.into(), Some(5))
                .await
                .expect("search unrestricted control corpus"),
        };
        assert!(hits.len() <= 5);
        let expected = format!("{chapter:03}.md");
        if !hits.iter().any(|hit| {
            hit["filename"] == expected
                && hit["volume"] == VOLUME
                && hit["line_start"] == 3
                && hit["line_end"] == 3
                && hit["excerpt"]
                    .as_str()
                    .is_some_and(|text| text.contains(evidence))
        }) {
            misses.push(query);
        }
        // Use independent corpus labels rather than the scope's own allows().
        if hits.iter().any(|hit| {
            let index = hit["filename"].as_str().unwrap().trim_end_matches(".md");
            index.parse::<usize>().unwrap() >= REWRITE
        }) {
            leaks.push(query);
        }
    }
    json!({
        "top5": rate(QUESTIONS.len() - misses.len(), QUESTIONS.len()),
        "leakage": rate(leaks.len(), QUESTIONS.len()),
        "misses": misses,
        "leaks": leaks,
        "elapsed_ms": started.elapsed().as_millis(),
    })
}

async fn tool_checks(book: &Book) -> Value {
    let scope = writing_scope(book.path(), &chapter_request(REWRITE));
    let search = |query, fallback| search_with_recovery(book.path(), &scope, query, fallback, 5);
    let found = search("NOVA", "quasar").await;
    let recovered = search("quasar", "NOVA").await;
    let fallback_only = search("  ", "NOVA").await;
    let missing = search("  ", "").await;
    // Use an absent word so success on the first attempt cannot hide a duplicate retry.
    let duplicate = search("quasar", " quasar ").await;
    let empty = search("quasar", "sirius").await;
    let no_history = search_with_recovery(
        book.path(),
        &writing_scope(book.path(), &chapter_request(1)),
        "quasar",
        "NOVA",
        5,
    )
    .await;

    // An unreadable chapter must be distinguishable from a valid empty search.
    let broken = book.0.join("broken");
    let volume = broken.join("chapters").join(VOLUME);
    fs::create_dir_all(&volume).unwrap();
    fs::write(volume.join("001.md"), [0xff, 0xff]).unwrap();
    let failed = search_with_recovery(broken.to_str().unwrap(), &scope, "NOVA", "", 5).await;
    let result: Value = serde_json::from_str(&recovered.as_tool_result()).unwrap();
    json!({
        "first_attempt": found.is_evidence_ready() && found.attempts == 1
            && found.hits[0]["filename"] == "019.md",
        "fallback": recovered.is_evidence_ready() && recovered.attempts == 2
            && result["fallback_query"] == "NOVA" && result["hits"][0]["filename"] == "019.md",
        "fallback_scoped": no_history.status == SearchStatus::Empty
            && no_history.attempts == 2 && no_history.hits.is_empty(),
        "fallback_only": fallback_only.is_evidence_ready() && fallback_only.attempts == 1
            && fallback_only.hits[0]["filename"] == "019.md",
        "deduplicated": duplicate.status == SearchStatus::Empty && duplicate.attempts == 1
            && !duplicate.is_evidence_ready(),
        "invalid_query": missing.status == SearchStatus::InvalidQuery
            && !missing.is_evidence_ready() && missing.attempts == 0 && missing.error.is_some(),
        "empty": empty.status == SearchStatus::Empty && empty.attempts == 2
            && !empty.is_evidence_ready() && empty.error.is_none(),
        "read_failure": failed.status == SearchStatus::Failed && failed.error.is_some()
            && !failed.is_evidence_ready(),
    })
}

fn refused(reply: &ToolReply) -> bool {
    !reply.success
        && !reply.text.contains(FUTURE_SECRET)
        && serde_json::from_str::<Value>(&reply.text)
            .is_ok_and(|data| data["must_not_invent"] == true)
}

async fn dispatch_checks(book: &Book) -> Value {
    let chapters: Vec<_> = (1..=80)
        .map(|number| {
            let summary = match number {
                REWRITE => "交班后前往灯塔",
                61 => FUTURE_SECRET,
                _ => "",
            };
            json!({"id": format!("ch-{number}"), "level": 2,
            "title": format!("第{number}章"), "summary": summary})
        })
        .collect();
    let outline = json!({"title":"雾港往事","volumes":[{
        "id":"fog","level":1,"title":VOLUME,"summary":FUTURE_SECRET,"children":chapters
    }]});
    fs::write(book.0.join("outline.yaml"), outline.to_string()).unwrap();
    let summary = |id, chapter, content| {
        json!({
            "id": id, "volume": VOLUME, "tier": 1, "start_chapter": chapter, "end_chapter": chapter,
            "title": id, "content":content, "created_at":"2026-01-01", "sub_summary_ids":[]
        })
    };
    let store = serde_json::from_value(json!({"summaries":[
        summary("prior", 59, "沈青在水闸交班"), summary("future", 61, FUTURE_SECRET)
    ]}))
    .unwrap();
    write_summary_store(book.path(), &store).unwrap();

    let request = chapter_request(REWRITE);
    let run = WritingContext::load(book.path(), &request);
    let pack = run.pack(book.path(), &request, None, None, false).await;
    let tools = WritingTools {
        project_path: book.path(),
        run: &run,
        pack: &pack,
    };
    let call = async |tool: &str, args: Value| tools.dispatch(tool, &args, "").await;
    let read = async |file: &str, start: u64| {
        call(
            "read_chapter",
            json!({"volume": VOLUME, "filename":file, "line_start":start}),
        )
        .await
    };
    let visible = read("019.md", 3).await;
    let source: Value = serde_json::from_str(&visible.text).unwrap();
    let list = call("list_chapters", json!({})).await;
    let listed: Value = serde_json::from_str(&list.text).unwrap();
    let summaries = call("list_arc_summaries", json!({})).await;
    let prior = call("read_arc_summary", json!({"summary_id":"prior"})).await;
    let future = call("read_arc_summary", json!({"summary_id":"future"})).await;
    let focused = call("get_outline", json!({})).await;
    let overridden = call("prepare_chapter_context", json!({"chapter_index": 72})).await;
    let fallback = tools
        .dispatch("search_novel_text", &json!({}), "NOVA")
        .await;
    let first = chapter_request(1);
    let opening = WritingContext::load(book.path(), &first);
    let opening_pack = opening.pack(book.path(), &first, None, None, false).await;
    let first_tools = WritingTools {
        project_path: book.path(),
        run: &opening,
        pack: &opening_pack,
    };
    let first_read = first_tools
        .dispatch(
            "read_chapter",
            &json!({"volume":VOLUME, "filename":"001.md"}),
            "",
        )
        .await;
    json!({
        "read_lines": visible.success && source["volume"] == VOLUME && source["filename"] == "019.md"
            && source["line_start"] == 3 && source["line_end"] == 3
            && source["content"] == "The code printed on the chart was Nova.\n",
        "line_out_of_range": refused(&read("019.md", 4).await),
        "only_past_chapters": list.success && listed.as_array().is_some_and(|chapters| chapters.len() == 59)
            && !list.text.contains("060.md") && !list.text.contains("061.md"),
        "reject_target": refused(&read("060.md", 1).await),
        "reject_future": refused(&read("061.md", 1).await),
        "reject_first": refused(&first_read),
        "reject_unknown": refused(&call("unknown_writing_tool", json!({})).await),
        "scoped_summaries": summaries.success && summaries.text.contains("prior")
            && !summaries.text.contains("future") && prior.success
            && prior.text.contains("沈青在水闸交班") && refused(&future),
        "focused_outline": focused.success && focused.text.contains("交班后前往灯塔")
            && !focused.text.contains(FUTURE_SECRET),
        "fixed_scope": overridden.success && overridden.text.contains("交班后前往灯塔")
            && !overridden.text.contains(FUTURE_SECRET),
        "missing_query_recovery": fallback.success && fallback.search == Some(SearchStatus::Found)
            && fallback.text.contains("019.md"),
    })
}

async fn cross_volume_checks(book: &Book) -> Value {
    // Volume names have no ordinal, and filesystem order differs from outline order.
    let other = Book(book.0.join("cross-volume"));
    let mut volumes = Vec::new();
    for (name, line) in [
        ("雪山", "雪山的暗号是飞鸿。"),
        (VOLUME, "雾港的暗号是雨燕。"),
        ("东岸", "东岸的暗号是流星。"),
    ] {
        let dir = other.0.join("chapters").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("001.md"), format!("# 第1章\n\n{line}\n")).unwrap();
        volumes.push(json!({
            "id": name, "title": name, "level": 1,
            "children": [{"id": format!("{name}-1"), "title": "第1章", "level": 2}]
        }));
    }
    let outline = json!({"title":"迷航", "volumes": volumes});
    fs::write(other.0.join("outline.yaml"), outline.to_string()).unwrap();
    let request = chapter_request(1);
    let scope = writing_scope(other.path(), &request);
    let hits = retrieve(&other, &request, "暗号").await;
    let pack = build_chapter_context_pack(other.path(), request).await;
    json!({
        "ambiguous_sources": scope.chapter_rank("第1章").is_none()
            && scope.chapter_rank("001.md").is_none() && scope.chapter_rank("雪山/001.md") == Some(1),
        "outline_order": hits.len() == 1 && hits[0]["volume"] == "雪山"
            && hits[0]["excerpt"] == "雪山的暗号是飞鸿。",
        "correct_bridge": pack["opening_bridge"]["source"]["volume"] == "雪山"
            && !pack.to_string().contains("雨燕") && !pack.to_string().contains("流星"),
    })
}

async fn rewrite_checks(book: &Book) -> Value {
    let request = chapter_request(REWRITE);
    let first = retrieve(book, &request, "NOVA").await;
    let reference = "雾港 - 第19章";
    let source = fs::read_to_string(book.0.join("chapters").join(VOLUME).join("019.md")).unwrap();
    let delta = json!({
        "version": 1, "chapter_ref": reference, "content_hash": stable_summary_hash(&source),
        "warnings": [], "blocked_count": 0, "warning_count": 0, "valid_count": 1,
        "raw_model_text": "",
        "candidates": [{
            "category": "plot_thread", "name": "海图暗码", "change_type": "planted",
            "summary": "海图暗码是 Nova", "source_chapter": reference,
            "known_by": ["沈清"], "confidence": 1.0,
            "evidence": "The code printed on the chart was Nova."
        }]
    });
    let applied = apply_state_delta(book.path().into(), delta.to_string(), vec![0])
        .await
        .unwrap();
    assert!(applied.success, "{:?}", applied.error);
    let scope = writing_scope(book.path(), &request);
    let run = WritingContext::load(book.path(), &request);
    let pack = run.pack(book.path(), &request, None, None, false).await;
    let tools = WritingTools {
        project_path: book.path(),
        run: &run,
        pack: &pack,
    };
    let informed = tools
        .dispatch("get_character_knowledge", &json!({"name":"沈清"}), "")
        .await;
    let unaware = tools
        .dispatch("get_character_knowledge", &json!({"name":"沈青"}), "")
        .await;
    let lookup = json!({"category":"plot_thread","name":"海图暗码","query":"nova","last_n":1});
    let state = tools.dispatch("get_story_state", &lookup, "").await;
    let history: Value = serde_json::from_str(&state.text).unwrap();
    let latest = &history["latest"][0];
    let before = &run.memory;
    let disclosed = before.character_knowledge("沈清");
    let unknown = before.character_knowledge("沈青");
    let saved = save_chapter(
        book.path().into(),
        VOLUME.into(),
        "019.md".into(),
        "# 第19章\n\nThe code printed on the chart was Rook.\n".into(),
    )
    .await
    .unwrap();
    assert!(saved.success);
    let edited = retrieve(book, &request, "ROOK").await;
    let old = retrieve(book, &request, "NOVA").await;
    let after = StoryMemory::load(book.path(), &scope);
    let rewritten = WritingContext::load(book.path(), &request);
    let pack = rewritten
        .pack(book.path(), &request, None, None, false)
        .await;
    let refreshed = WritingTools {
        project_path: book.path(),
        run: &rewritten,
        pack: &pack,
    }
    .dispatch("get_story_state", &lookup, "")
    .await;
    let cleared: Value = serde_json::from_str(&refreshed.text).unwrap();
    json!({
        "dynamic_tool": state.success && history["returned"] == 1
            && latest["name"] == "海图暗码" && latest["source_ref"] == "雾港/019.md"
            && latest["line_start"] == 3 && latest["line_end"] == 3
            && latest["known_by"] == json!(["沈清"])
            && latest["evidence"] == "The code printed on the chart was Nova."
            && history["transitions"][0] == *latest,
        "invalidate_dynamic_tool": refreshed.success && cleared["returned"] == 0
            && cleared["latest"] == json!([]) && cleared["transitions"] == json!([])
            && !pack["dynamic_story_state"].to_string().contains("Nova"),
        "replaced_same_length": !first.is_empty() && old.is_empty()
            && edited.first().is_some_and(|hit| hit["filename"] == "019.md"),
        "no_evidence": retrieve(book, &request, "quasar").await.is_empty(),
        "first_chapter": retrieve(book, &chapter_request(1), "青铜钥匙").await.is_empty(),
        "disclosure_tool": informed.success && informed.text.contains("海图暗码是 Nova")
            && informed.text.contains("019.md") && refused(&unaware) && !unaware.text.contains("Nova"),
        "explicit_disclosure": disclosed.iter().any(|fact| fact["fact"] == "海图暗码是 Nova"
            && fact["source_ref"] == reference && fact["volume"] == VOLUME
            && fact["filename"] == "019.md" && fact["line_start"] == 3 && fact["line_end"] == 3
            && fact["evidence"] == "The code printed on the chart was Nova.")
            && unknown.is_empty(),
        "invalidate_memory": before.entries.iter().any(is_active_thread)
            && after.is_stale(reference) && after.character_knowledge("沈清").is_empty()
            && !after.entries.iter().any(is_active_thread)
            && !pack.to_string().contains("海图暗码是 Nova"),
    })
}

async fn context_checks(book: &Book) -> Value {
    let mut request = chapter_request(REWRITE);
    request.involved_characters = vec!["沈青".into()];
    let entries = serde_json::from_value::<Vec<_>>(json!([
        {"id":"shen", "category":"character", "name":"沈青", "description":"雾港巡夜人"}
    ]))
    .unwrap();
    write_knowledge_entries(book.path(), &entries).unwrap();
    let states: Vec<CharacterStateSnapshot> = serde_json::from_value(json!([
        {
            "character_id":"shen", "character_name":"沈青", "chapter_ref":"雾港 - 第59章",
            "snapshot":{"location":"城北水闸","power_level":"筑基","key_possessions":["青铜钥匙"]},
            "created_at":"2026-01-01"
        },
        {
            "character_id":"shen", "character_name":"沈青", "chapter_ref":"雾港 - 第61章",
            "snapshot":{"location":"密室","power_level":"金丹","secrets_known":[FUTURE_SECRET]},
            "created_at":"2026-01-02"
        }
    ]))
    .unwrap();
    write_all_character_states(book.path(), &states).unwrap();
    let run = WritingContext::load(book.path(), &request);
    let pack = run.pack(book.path(), &request, None, None, false).await;
    let tools = WritingTools {
        project_path: book.path(),
        run: &run,
        pack: &pack,
    };
    let state = tools
        .dispatch("get_character_state", &json!({"name":"沈青"}), "")
        .await;
    let future = tools
        .dispatch(
            "get_character_state",
            &json!({"name":"沈青","chapter":"雾港 - 第61章"}),
            "",
        )
        .await;
    let snapshot = &pack["characters"][0]["latest_state"]["snapshot"];

    // Force real truncation without adding megabytes to the retrieval fixture.
    let oversized = format!("# 第58章\n{}\n", "海雾遮住了灯塔。".repeat(30_000));
    fs::write(
        book.0.join("chapters").join(VOLUME).join("058.md"),
        oversized,
    )
    .unwrap();
    let large = build_chapter_context_pack(book.path(), request).await;
    let budget = &large["budget"];
    let included = budget["previous_included_chars"].as_u64().unwrap();
    json!({
        "known_state": snapshot["location"] == "城北水闸" && snapshot["power_level"] == "筑基"
            && snapshot["key_possessions"][0] == "青铜钥匙",
        "state_tool": state.success && state.text.contains("城北水闸")
            && !state.text.contains(FUTURE_SECRET) && refused(&future),
        "no_future_secret": !pack.to_string().contains(FUTURE_SECRET),
        "history_truncated": included < budget["previous_source_chars"].as_u64().unwrap()
            && included <= budget["previous_content_budget_chars"].as_u64().unwrap(),
        "recent_preserved": large["opening_bridge"]["source"]["filename"] == "059.md",
        "within_budget": budget["estimated_tokens"].as_u64().unwrap()
            <= budget["input_budget_tokens"].as_u64().unwrap(),
    })
}

fn quality_checks() -> Value {
    let context = QualityContext {
        character_states: vec![
            json!({"name":"顾停","latest_state":{"snapshot":{"physical_state":"已死"}}}),
            json!({"name":"沈青","latest_state":{"snapshot":{"location":"城北水闸"}}}),
        ],
        plot_threads: vec![json!({"name":"铜符真相","attributes":{"status":"resolved"}})],
        required_beats: Some(vec!["归还青铜钥匙".into(), "敲响铜钟".into()]),
        ..Default::default()
    };
    let inspect =
        |text| analyze_write_quality(text, None, None, false, None, Some(&context)).metrics;
    let good = inspect("沈青在城北水闸归还青铜钥匙，随后敲响铜钟。");
    json!({
        "death": inspect("顾停突然站起，抬手出剑。").character_state_conflicts > 0,
        "location": inspect("沈青从未到过城北水闸。").character_state_conflicts > 0,
        "resolved_plot": inspect("铜符真相仍未解开。").plot_thread_regressions > 0,
        "missing_beat": inspect("沈青归还青铜钥匙。").required_beats_missing == 1,
        "control": good.character_state_conflicts == 0 && good.plot_thread_regressions == 0
            && good.required_beats_total == 2 && good.required_beats_missing == 0,
    })
}

/// Human labels capture mistakes (e.g. a character knowing a secret early)
/// that cannot be measured reliably by matching words in a generated draft.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedDraft {
    id: String,
    serious_conflict: bool,
    required_beats: Vec<bool>,
    tool_results: Vec<bool>,
    elapsed_ms: u64,
    total_tokens: Option<u64>,
}

fn reviewed_metrics(drafts: &[ReviewedDraft]) -> Value {
    assert!(!drafts.is_empty(), "expected one or more reviewed drafts");
    let mut ids = std::collections::HashSet::new();
    for draft in drafts {
        assert!(
            !draft.id.trim().is_empty() && ids.insert(draft.id.trim()),
            "draft IDs must be nonempty and unique"
        );
    }
    let beats = drafts.iter().flat_map(|draft| &draft.required_beats);
    let tools = drafts.iter().flat_map(|draft| &draft.tool_results);
    let tokens: Option<u128> = drafts
        .iter()
        .map(|draft| draft.total_tokens.map(u128::from))
        .sum();
    let duration: u128 = drafts
        .iter()
        .map(|draft| u128::from(draft.elapsed_ms))
        .sum();
    json!({
        "drafts": drafts.len(),
        "serious_conflicts": rate(drafts.iter().filter(|draft| draft.serious_conflict).count(), drafts.len()),
        "required_beat_coverage": rate(beats.clone().filter(|covered| **covered).count(), beats.count()),
        "tool_success": rate(tools.clone().filter(|success| **success).count(), tools.count()),
        "total_tokens": tokens,
        "elapsed_ms": duration,
    })
}

#[test]
fn reviewed_metrics_weight_by_observation_and_preserve_missing_usage() {
    let drafts: Vec<ReviewedDraft> = serde_json::from_value(json!([
        {"id":"A","serious_conflict":true,"required_beats":[false,true],"tool_results":[],
            "elapsed_ms":100,"total_tokens":32},
        {"id":"B","serious_conflict":false,"required_beats":[true],"tool_results":[],
            "elapsed_ms":80}
    ]))
    .unwrap();
    let result = reviewed_metrics(&drafts);
    assert_eq!(result["serious_conflicts"], rate(1, 2));
    assert_eq!(result["required_beat_coverage"], rate(2, 3));
    assert_eq!(result["elapsed_ms"], 180);
    assert!(result["tool_success"]["rate"].is_null());
    assert!(result["total_tokens"].is_null());
}

#[tokio::test]
async fn story_continuity_suite() {
    let started = Instant::now();
    let book = Book::new();
    // Prime the same index with later chapters first. A scoped cache hit must
    // still refer exclusively to historical text.
    let unrestricted = retrieval_checks(&book, None).await;
    let retrieval = retrieval_checks(&book, Some(&chapter_request(REWRITE))).await;
    let scenarios = json!({
        "tools": tool_checks(&book).await,
        "dispatch": dispatch_checks(&book).await,
        "cross_volume": cross_volume_checks(&book).await,
        "rewrite": rewrite_checks(&book).await,
        "context": context_checks(&book).await,
        "quality": quality_checks(),
    });
    let elapsed_ms = started.elapsed().as_millis();
    let reviewed = env::var_os("NOVEL_EVAL_RUNS").map(|path| {
        let raw = fs::read_to_string(path).expect("read NOVEL_EVAL_RUNS");
        let drafts: Vec<ReviewedDraft> = serde_json::from_str(&raw).expect("parse NOVEL_EVAL_RUNS");
        reviewed_metrics(&drafts)
    });
    let report = json!({
        "version": 1,
        "offline": {
            "unrestricted_control": unrestricted,
            "retrieval": retrieval,
            "scenarios": scenarios,
            "elapsed_ms": elapsed_ms,
        },
        "reviewed_generation": reviewed
    });
    println!("NOVEL_EVAL {report}");
    if let Some(path) = env::var_os("NOVEL_EVAL_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap())
            .expect("write NOVEL_EVAL_REPORT");
    }
    assert_ne!(
        unrestricted["leakage"]["count"], 0,
        "the control no longer exercises the chapter boundary"
    );
    assert!(
        retrieval["top5"]["rate"].as_f64().unwrap() >= 0.95,
        "{retrieval}"
    );
    assert_eq!(retrieval["leakage"]["count"], 0, "{retrieval}");
    for (suite, checks) in scenarios.as_object().unwrap() {
        for (name, passed) in checks.as_object().unwrap() {
            assert_eq!(passed, true, "{suite}.{name} failed");
        }
    }
}

#[path = "live_evaluation.rs"]
mod live;
