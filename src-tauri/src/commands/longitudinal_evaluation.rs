//! Twenty chapters use the production writing loop and editor state-confirmation
//! path. The loopback fixture validates the harness without a paid model call.
//! The opt-in live run measures model output against the same chapter schedule.
use super::agent::{run_writing, WritingRequest};
use super::agent_context::ChapterContextRequest;
use super::agent_runtime::{AgentManager, AgentRunEvent};
use super::state_delta::{apply_state_delta, StateDeltaApplyReport};
use super::story_memory::StoryMemory;
use super::story_scope::writing_scope;
use super::summaries::stable_summary_hash;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const CHAPTERS: usize = 20;
const HOLDERS: [&str; 3] = ["林岚", "周砚", "叶微"];
const STATIONS: [&str; 5] = ["山口驿站", "石桥灯塔", "旧港仓房", "北岸哨所", "雾岭观测站"];
const SIGNALS: [&str; CHAPTERS] = [
    "铜铃一响",
    "潮水撞石",
    "木桨三声",
    "铁门轻颤",
    "风中短哨",
    "远处汽笛",
    "窗棂两叩",
    "碎冰落水",
    "灯罩碰响",
    "旧钟停摆",
    "石阶回音",
    "纸页翻动",
    "绳索绷紧",
    "屋瓦滚珠",
    "玻璃轻鸣",
    "船锚落底",
    "木板吱呀",
    "山雀惊飞",
    "井绳磨响",
    "晨钟将起",
];

struct Book(PathBuf);

impl Book {
    fn new() -> Self {
        let root = env::temp_dir().join(format!("novel-arc20-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("chapters/雾灯远航")).unwrap();
        Self(root)
    }

    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }

    fn chapter(&self, n: usize) -> PathBuf {
        self.0.join(format!("chapters/雾灯远航/{n:03}.md"))
    }

    fn memory_before(&self, n: usize) -> StoryMemory {
        let scope = writing_scope(
            self.path(),
            &ChapterContextRequest {
                volume_title: Some("雾灯远航".into()),
                volume_folder: Some("雾灯远航".into()),
                chapter_title: Some(format!("第{n:02}夜")),
                chapter_filename: Some(format!("{n:03}.md")),
                chapter_index: Some(n),
                ..Default::default()
            },
        );
        StoryMemory::load(self.path(), &scope)
    }
}

impl Drop for Book {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn config(key: &str) -> String {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn live_endpoint(endpoint: &str) -> Result<String, &'static str> {
    let parsed = reqwest::Url::parse(endpoint).map_err(|_| "invalid LLM_API_URL")?;
    let loopback = matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "[::1]" | "::1")
    );
    if !(parsed.scheme() == "https" || (parsed.scheme() == "http" && loopback))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("use HTTPS or loopback HTTP without credentials, query or fragment");
    }
    Ok(if parsed.path() == "/" {
        format!("{}/v1", endpoint.trim_end_matches('/'))
    } else {
        endpoint.to_owned()
    })
}

fn story_from(raw: &str) -> Option<&str> {
    raw.trim()
        .strip_prefix("<story>")?
        .strip_suffix("</story>")
        .filter(|s| !s.trim().is_empty() && !s.contains("<story>") && !s.contains("</story>"))
}

struct ChapterTask {
    n: usize,
    giver: &'static str,
    recipient: &'static str,
    place: &'static str,
    prior: Option<&'static str>,
    signal: &'static str,
}

impl ChapterTask {
    fn new(n: usize) -> Self {
        assert!((1..=CHAPTERS).contains(&n));
        Self {
            n,
            giver: HOLDERS[(n - 1) % HOLDERS.len()],
            recipient: HOLDERS[n % HOLDERS.len()],
            place: STATIONS[(n - 1) % STATIONS.len()],
            prior: n.checked_sub(2).map(|i| SIGNALS[i]),
            signal: SIGNALS[n - 1],
        }
    }

    fn night(&self) -> String {
        format!("第{:02}夜", self.n)
    }

    fn chapter_ref(&self) -> String {
        format!("雾灯远航 - {}", self.night())
    }

    fn arrival(&self) -> String {
        format!("{}抵达{}", self.recipient, self.place)
    }

    fn transfer(&self) -> String {
        format!("{}把乌木匣交给{}", self.giver, self.recipient)
    }

    fn plot_evidence(&self) -> &'static str {
        if self.n == CHAPTERS {
            "旧海图的银色纹章来自雾岭观测站的旧航标"
        } else if self.n == 1 {
            "队伍开始核查旧海图的银色纹章，来历仍有缺口"
        } else {
            "队伍核对旧海图的银色纹章，来历仍有缺口"
        }
    }

    fn plot_after(&self) -> &'static str {
        if self.n == CHAPTERS {
            "来自雾岭观测站的旧航标"
        } else {
            "仍有缺口"
        }
    }

    fn semantic_beats(&self) -> Vec<String> {
        vec![
            format!(
                "{}在{}当场接过{}交出的乌木匣并妥善保管。",
                self.recipient, self.place, self.giver
            ),
            if self.n == CHAPTERS {
                "队伍核实银色纹章来自雾岭观测站的旧航标，完成来历调查。".into()
            } else {
                "队伍当场核对海图银色纹章的线索，尚未确认来历。".into()
            },
            self.prior.map_or_else(
                || "队伍带着受潮的旧海图初次集合，开始共同航程。".into(),
                |signal| format!("人物针对上一夜的{signal}作出现场反应后继续航程。"),
            ),
        ]
    }

    fn required_beats(&self) -> Vec<String> {
        let mut beats = self.semantic_beats();
        beats.extend([
            format!("原词：{}", self.night()),
            format!("原词：{}", self.arrival()),
            format!("原词：{}", self.transfer()),
            format!("原词：{}", self.plot_evidence()),
            format!("原词：{}", self.signal),
        ]);
        if let Some(prior) = self.prior {
            beats.push(format!("原词：{prior}"));
        }
        beats
    }

    fn body_checks(&self, body: &str) -> Value {
        let tail_at = body.char_indices().rev().nth(79).map_or(0, |(i, _)| i);
        json!({
            "time":body.contains(&self.night()),
            "arrival":body.contains(&self.arrival()),
            "transfer":body.contains(&self.transfer()),
            "prior_hook":self.prior.is_none_or(|prior|body.contains(prior)),
            "map_clue":body.contains(self.plot_evidence()),
            "ending_hook":body[tail_at..].contains(self.signal),
            "length":body.chars().filter(|c|!c.is_whitespace()).count()>=150,
            "story_chars":body.chars().count(),
        })
    }
}

fn body_passed(checks: &Value) -> bool {
    [
        "time",
        "arrival",
        "transfer",
        "prior_hook",
        "map_clue",
        "ending_hook",
        "length",
    ]
    .iter()
    .all(|key| checks[*key] == true)
}

fn semantic_passed(metrics: &Value, task: &ChapterTask) -> bool {
    metrics["semantic_review_status"] == "pass"
        && metrics["semantic_review_score"]
            .as_u64()
            .is_some_and(|s| s >= 60)
        && metrics["semantic_beats_total"].as_u64() == Some(task.semantic_beats().len() as u64)
        && metrics["semantic_beats_covered"] == metrics["semantic_beats_total"]
}

fn sentence_evidence(body: &str, anchor: &str) -> Option<String> {
    body.split_inclusive(['。', '！', '？', '\n'])
        .map(str::trim)
        .find(|sentence| sentence.contains(anchor) && sentence.chars().count() <= 240)
        .map(ToOwned::to_owned)
}

struct Confirmation {
    confirmed: bool,
    applied_count: usize,
    source_bound: bool,
    reason: &'static str,
}

impl Confirmation {
    fn refused(reason: &'static str) -> Self {
        Self {
            confirmed: false,
            applied_count: 0,
            source_bound: false,
            reason,
        }
    }
}

async fn confirm_chapter_state(
    book: &Book,
    task: &ChapterTask,
    body: &str,
    metrics: &Value,
) -> Confirmation {
    if !body_passed(&task.body_checks(body)) {
        return Confirmation::refused("body_contract_failed");
    }
    if !semantic_passed(metrics, task) {
        return Confirmation::refused("semantic_review_not_passed");
    }
    if metrics["quality"] == "blocked" {
        return Confirmation::refused("local_quality_blocked");
    }
    let anchors = [
        task.transfer(),
        task.arrival(),
        task.night(),
        task.plot_evidence().into(),
    ];
    let Some(evidence) = anchors
        .iter()
        .map(|anchor| sentence_evidence(body, anchor))
        .collect::<Option<Vec<_>>>()
    else {
        return Confirmation::refused("evidence_not_located");
    };
    // Location before this scene is retained only when it was already confirmed
    // for this particular character. A different character's location is no proof.
    let prior_memory = book.memory_before(task.n);
    let character_before =
        prior_memory.dynamic_state(Some("character"), Some(task.recipient), None, 5)["latest"]
            .as_array()
            .and_then(|items| items.first())
            .and_then(|event| event["after"].as_str())
            .map(ToOwned::to_owned);
    let chapter_ref = task.chapter_ref();
    let candidates = vec![
        json!({"category":"item","name":"乌木匣","change_type":"updated",
            "summary":evidence[0],"before":task.giver,"after":task.recipient,
            "source_chapter":chapter_ref,"evidence":evidence[0],"confidence":1.0}),
        json!({"category":"character","name":task.recipient,"change_type":"moved",
            "summary":evidence[1],"before":character_before,"after":task.place,
            "source_chapter":chapter_ref,"known_by":[task.giver,task.recipient],
            "evidence":evidence[1],"confidence":1.0}),
        json!({"category":"timeline","name":"主线时间轴","change_type":"advanced",
            "summary":evidence[2],"before":(task.n>1).then(||format!("第{:02}夜",task.n-1)),
            "after":task.night(),"source_chapter":chapter_ref,
            "known_by":[task.giver,task.recipient],"evidence":evidence[2],"confidence":1.0}),
        json!({"category":"plot_thread","name":"海图银纹的来历",
            "change_type":if task.n==CHAPTERS {"resolved"} else if task.n==1 {"planted"} else {"advanced"},
            "summary":evidence[3],"before":(task.n>1).then_some("仍有缺口"),
            "after":task.plot_after(),"source_chapter":chapter_ref,
            "known_by":[task.giver,task.recipient],"evidence":evidence[3],"confidence":1.0}),
    ];
    let Ok(raw) = fs::read_to_string(book.chapter(task.n)) else {
        return Confirmation::refused("chapter_not_saved");
    };
    if raw != format!("# {}\n\n{body}\n", task.night()) {
        return Confirmation::refused("reviewed_chapter_changed");
    }
    let report = json!({
        "version":1,"chapter_ref":chapter_ref,"content_hash":stable_summary_hash(&raw),
        "candidates":candidates,"warnings":[],"blocked_count":0,
        "warning_count":0,"valid_count":candidates.len(),"raw_model_text":""
    });
    let applied = apply_state_delta(
        book.path().into(),
        report.to_string(),
        (0..candidates.len()).collect(),
    )
    .await;
    let Ok(result) = applied else {
        return Confirmation::refused("state_apply_failed");
    };
    let Some(applied) = result
        .data
        .as_deref()
        .and_then(|raw| serde_json::from_str::<StateDeltaApplyReport>(raw).ok())
    else {
        return Confirmation::refused("state_apply_report_missing");
    };
    if !result.success
        || applied.applied_count != candidates.len()
        || applied.applied.len() != candidates.len()
        || applied.skipped_count != 0
        || applied.blocked_count != 0
        || applied.character_state_error.is_some()
        || applied.summary_error.is_some()
    {
        return Confirmation {
            applied_count: applied.applied_count,
            ..Confirmation::refused("state_apply_incomplete")
        };
    }
    let memory = book.memory_before(task.n + 1);
    let source_ref = format!("雾灯远航/{:03}.md", task.n);
    let source_bound = candidates.iter().all(|candidate| {
        let state = memory.dynamic_state(
            candidate["category"].as_str(),
            candidate["name"].as_str(),
            None,
            5,
        );
        state["latest"].as_array().is_some_and(|events| {
            events.iter().any(|event| {
                let quote = candidate["evidence"].as_str().unwrap();
                let Some(offset) = raw.find(quote) else {
                    return false;
                };
                let line_start = raw[..offset].bytes().filter(|b| *b == b'\n').count() + 1;
                let line_end = line_start + quote.bytes().filter(|b| *b == b'\n').count();
                event["after"] == candidate["after"]
                    && event["chapter"] == chapter_ref
                    && event["source_ref"] == source_ref
                    && event["evidence"] == quote
                    && event["line_start"].as_u64() == Some(line_start as u64)
                    && event["line_end"].as_u64() == Some(line_end as u64)
            })
        })
    });
    Confirmation {
        confirmed: source_bound,
        applied_count: applied.applied_count,
        source_bound,
        reason: if source_bound {
            "confirmed"
        } else {
            "dynamic_source_binding_failed"
        },
    }
}

fn generation_request(
    book: &Book,
    task: &ChapterTask,
    endpoint: &str,
    key: &str,
    model: &str,
) -> WritingRequest {
    let previous_instruction = task.prior.map_or_else(
        || "写出林岚、周砚和叶微三人带着受潮的旧海图首次会合，并在本夜实际启程的动作。".into(),
        |signal| {
            format!(
                "开场让人物听见上一夜的「{signal}」，立即做出具体反应，随后实际启程抵达下一站。"
            )
        },
    );
    let investigation = if task.n == CHAPTERS {
        "让队伍把纹章细节与现场旧航标的独有特征逐一比对，写清排除其他来源的实证。"
    } else {
        "让队伍展开海图，在现场将银色纹章与本地一条新线索具体比对，写出仍无法确定来历的原因。"
    };
    WritingRequest {
        project_path: book.path().into(), endpoint:endpoint.into(), api_key:key.into(), model:model.into(),
        system_prompt:"你是长篇连续小说作者。优先读取上下文包的 dynamic_story_state，遇到疑点可调用 get_story_state 和原文阅读工具。严格依据已核实前章和作者契约写作。标记为原词的短语应自然保留，不能用否定、回忆或计划冒充事件发生，不自行改变人物、物品持有人和时间顺序。".into(),
        user_prompt:format!(
            "连续长篇《雾灯远航》，撰写{}，约300字。{previous_instruction}今夜{}，{}，接收人必须当场接过并采取具体的安全保管动作，写明交接理由。{investigation}调查结果为「{}」。将这些句子自然写进现场场景。继续同一支队伍、同一只匣子和相邻航程，不要重置人物或道具。章末以「{}」的现场声音留下下一章钩子。不要输出章节标题。",
            task.night(),task.arrival(),task.transfer(),task.plot_evidence(),task.signal
        ),
        temperature:Some(0.2), max_tokens:Some(1500), max_tool_rounds:Some(4),
        auto_revise:Some(true), semantic_review:Some(true), resume_research:Some(false), skill_ids:None,
        volume_title:Some("雾灯远航".into()), volume_folder:Some("雾灯远航".into()),
        chapter_title:Some(task.night()), chapter_id:None,
        chapter_filename:Some(format!("{:03}.md",task.n)), chapter_index:Some(task.n),
        involved_characters:Some(vec![task.giver.into(),task.recipient.into()]),
        confirmed_context_pack:Some(json!({"chapter_contract":{
            "target_words":300,"scene_function":format!("{}，在{}完成保管交接并当场核查纹章。",task.night(),task.place),
            "ending_hook":format!("结尾现场响起「{}」，留下待回应的线索。",task.signal),
            "required_beats":task.required_beats(),"forbidden_moves":["不得省略本章规定的当面交接，不得让乌木匣在交接之外再次易主。"]
        }}).to_string()),
        proxy_enabled:None, proxy_url:None, llm_debug_enabled:Some(false), llm_long_context_enabled:Some(true),
    }
}

struct EvaluationOptions {
    chapter_timeout: Duration,
    total_timeout: Duration,
    stop_on_check_failure: bool,
}

async fn evaluate_twenty_chapters(
    endpoint: &str,
    key: &str,
    model: &str,
    options: EvaluationOptions,
) -> Value {
    let book = Book::new();
    let started = Instant::now();
    let mut chapters = Vec::new();
    let mut total_tokens = Some(0u64);
    for n in 1..=CHAPTERS {
        let remaining = options.total_timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            total_tokens = None;
            chapters.push(json!({"chapter":n,"generated":false,"failure":"suite_timeout"}));
            break;
        }
        let task = ChapterTask::new(n);
        let prior_state_ready = n == 1
            || book
                .memory_before(n)
                .dynamic_state(Some("item"), Some("乌木匣"), None, 5)["latest"]
                .as_array()
                .is_some_and(|events| {
                    events.iter().any(|e| {
                        e["after"] == task.giver
                            && e["source_ref"] == format!("雾灯远航/{:03}.md", n - 1)
                    })
                });
        let manager = AgentManager::default();
        let id = format!("arc20-{n:02}");
        let events = Arc::new(Mutex::new(Vec::<AgentRunEvent>::new()));
        let control = manager
            .start_headless_run(id.clone(), events.clone())
            .unwrap();
        let result = tokio::time::timeout(
            options.chapter_timeout.min(remaining),
            run_writing(
                None,
                control,
                generation_request(&book, &task, endpoint, key, model),
            ),
        )
        .await;
        let result = match result {
            Ok(Ok(generated)) if generated.success => generated,
            failed => {
                manager.cancel_run(&id);
                total_tokens = None;
                chapters.push(json!({"chapter":n,"generated":false,"failure":if failed.is_err() {"chapter_timeout"} else {"generation_failed"}}));
                break;
            }
        };
        let raw = result.data.unwrap_or_default();
        let Some(body) = story_from(&raw) else {
            total_tokens = None;
            chapters.push(json!({"chapter":n,"generated":false,"failure":"incomplete_story"}));
            break;
        };
        // No MutexGuard survives the following asynchronous state confirmation.
        let metrics = {
            let captured = events.lock().unwrap();
            captured
                .iter()
                .find(|e| e.event_type == "done")
                .map(|e| e.payload["metrics"].clone())
                .unwrap_or_default()
        };
        total_tokens = total_tokens
            .zip(metrics["total_tokens"].as_u64())
            .map(|(total, tokens)| total.saturating_add(tokens));
        let mut checks = task.body_checks(body);
        checks["prior_state_available"] = json!(prior_state_ready);
        checks["semantic_review_status"] = match metrics["semantic_review_status"].as_str() {
            Some("pass" | "warning" | "blocked") => metrics["semantic_review_status"].clone(),
            _ => Value::Null,
        };
        for field in [
            "semantic_review_error",
            "revision_review_error",
            "semantic_issue_codes",
            "uncovered_beat_numbers",
            "blocked_rule_codes",
            "missing_literal_count",
            "expanded_literal_count",
            "research_rounds",
        ] {
            checks[field] = metrics[field].clone();
        }
        checks["semantic_score"] = metrics["semantic_review_score"].clone();
        checks["semantic_passed"] = json!(semantic_passed(&metrics, &task));
        checks["semantic_beats_total"] = metrics["semantic_beats_total"].clone();
        checks["semantic_beats_covered"] = metrics["semantic_beats_covered"].clone();
        checks["local_quality_blocked"] = json!(metrics["blocked_rule_codes"]
            .as_array()
            .is_none_or(|codes| !codes.is_empty()));
        checks["revision_attempted"] = json!(metrics["revision_attempted"] == true);
        checks["revised"] = json!(metrics["revised"] == true);
        checks["state_tool_calls"] =
            json!(metrics["tool_names"].as_array().map_or(0, |names| names
                .iter()
                .filter(|name| *name == "get_story_state")
                .count()));
        checks["elapsed_ms"] = metrics["elapsed_ms"].clone();
        checks["total_tokens"] = metrics["total_tokens"].clone();
        let confirmation =
            if fs::write(book.chapter(n), format!("# {}\n\n{body}\n", task.night())).is_ok() {
                confirm_chapter_state(&book, &task, body, &metrics).await
            } else {
                Confirmation::refused("chapter_save_failed")
            };
        checks["state_confirmed"] = json!(confirmation.confirmed);
        checks["applied_count"] = json!(confirmation.applied_count);
        checks["source_bound"] = json!(confirmation.source_bound);
        checks["confirmation_status"] = json!(confirmation.reason);
        let passed = body_passed(&checks)
            && prior_state_ready
            && semantic_passed(&metrics, &task)
            && checks["local_quality_blocked"] == false
            && confirmation.confirmed;
        checks["passed"] = json!(passed);
        chapters.push(json!({"chapter":n,"generated":true,"checks":checks}));
        // A rejected state cannot be treated as the next chapter's established
        // history. Every mode must produce all twenty confirmed chapters.
        if !confirmation.confirmed || (options.stop_on_check_failure && !passed) {
            break;
        }
    }
    let generated = chapters.iter().filter(|c| c["generated"] == true).count();
    let confirmed = chapters
        .iter()
        .filter(|c| c["checks"]["state_confirmed"] == true)
        .count();
    let all_passed =
        confirmed == CHAPTERS && chapters.iter().all(|c| c["checks"]["passed"] == true);
    json!({
        "version":2,"suite":"arc20","attempted_count":chapters.len(),
        "generated_count":generated,"confirmed_count":confirmed,"completed":confirmed,
        "expected":CHAPTERS,"all_passed":all_passed,"chapters":chapters,
        "elapsed_ms":started.elapsed().as_millis() as u64,"total_tokens":total_tokens,
        "state_confirmation":"synthetic_author_confirmation_after_evidence_and_semantic_review",
    })
}

fn assert_complete(report: &Value, strict: bool) {
    let last_attempt = report["chapters"].as_array().and_then(|rows| rows.last());
    assert_eq!(
        report["generated_count"].as_u64(),
        Some(CHAPTERS as u64),
        "twenty-chapter writing run incomplete, last attempt {last_attempt:?}"
    );
    assert_eq!(
        report["confirmed_count"].as_u64(),
        Some(CHAPTERS as u64),
        "twenty-chapter state chain incomplete, last attempt {last_attempt:?}"
    );
    if strict {
        assert_eq!(
            report["all_passed"], true,
            "continuity, source binding or semantic review missed"
        );
    }
}

#[tokio::test]
#[ignore = "explicit paid twenty-chapter continuous writing evaluation"]
async fn live_twenty_chapter_continuity() {
    let endpoint = live_endpoint(&config("LLM_API_URL")).expect("unsafe LLM_API_URL");
    let key = config("LLM_API_KEY");
    let model = config("LLM_MODEL");
    let strict = env::var("NOVEL_LIVE_STRICT").as_deref() == Ok("1");
    let report = evaluate_twenty_chapters(
        &endpoint,
        &key,
        &model,
        EvaluationOptions {
            chapter_timeout: Duration::from_secs(150),
            total_timeout: Duration::from_secs(30 * 60),
            stop_on_check_failure: strict,
        },
    )
    .await;
    // Reports contain counters and fixed status values. No prose, credentials,
    // endpoint, model-generated errors or unrestricted tool names are exported.
    if let Some(path) = env::var_os("NOVEL_LIVE_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    println!("NOVEL_ARC20 {report}");
    assert_complete(&report, strict);
}

struct Relay(TcpListener);

impl Relay {
    async fn new() -> Self {
        Self(TcpListener::bind("127.0.0.1:0").await.unwrap())
    }

    async fn accept(&self) -> (TcpStream, Value) {
        let (mut stream, _) = self.0.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(
                n > 0 && bytes.len() < 1_000_000,
                "invalid synthetic HTTP request"
            );
            bytes.extend_from_slice(&buf[..n]);
            if let Some(i) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..i]).to_ascii_lowercase();
                assert!(headers.starts_with("post /v1/chat/completions "));
                let len: usize = headers
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= i + 4 + len {
                    return (
                        stream,
                        serde_json::from_slice(&bytes[i + 4..i + 4 + len]).unwrap(),
                    );
                }
            }
        }
    }

    async fn reply(stream: &mut TcpStream, content: &str) {
        let event = json!({"choices":[{"delta":{"content":content},"finish_reason":"stop"}],"usage":{"total_tokens":13}});
        let response = format!("data: {event}\n\ndata: [DONE]\n\n");
        let wire = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len());
        stream.write_all(wire.as_bytes()).await.unwrap();
    }
}

fn fixture_story(task: &ChapterTask) -> String {
    let opening = task.prior.map_or_else(
        || "队伍带着受潮的旧海图初次集合，约好共同走完这一段航程。".into(),
        |signal| {
            format!(
                "{signal}的余音刚散，{}侧耳辨清方向，便招呼同伴沿岸继续赶路。",
                task.recipient
            )
        },
    );
    format!(
        "<story>{}，{opening}\n\n{}。{}，接过匣子的人立刻扣紧皮带，抱在怀中，压低声音答应妥善保管。\n\n{}。他们把纸角上的刻痕同岸边路标逐一比过，又在空白处记下潮位。油灯晃动，湿袖扫过桌沿，守夜人只好拿手掌遮住风口。{}将记录交给同伴核看，确定没有漏项，才收起海图，准备沿下一段水路前行。窗外忽然传来{}。</story>",
        task.night(),task.arrival(),task.transfer(),task.plot_evidence(),task.giver,task.signal
    )
}

fn review_material(request: &Value) -> Value {
    let content = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["role"] == "user")
        .unwrap()["content"]
        .as_str()
        .unwrap();
    let raw = content
        .split_once("材料：\n")
        .unwrap()
        .1
        .split_once("\n\n输出 JSON")
        .unwrap()
        .0;
    serde_json::from_str(raw).unwrap()
}

#[tokio::test]
async fn loopback_twenty_chapters_follow_production_writing_and_confirmed_state_path() {
    let relay = Relay::new().await;
    let endpoint = format!("http://{}/v1", relay.0.local_addr().unwrap());
    let counts = Arc::new(Mutex::new([[0usize; 2]; CHAPTERS]));
    let observed = counts.clone();
    let mut server = tokio::spawn(async move {
        loop {
            let (mut stream, request) = relay.accept().await;
            assert!(request.get("tools").is_none());
            let semantic = request["messages"][0]["content"]
                .as_str()
                .unwrap()
                .contains("独立的长篇小说事实");
            if semantic {
                let material = review_material(&request);
                let draft = material["draft"].as_str().unwrap();
                let task = (1..=CHAPTERS)
                    .map(ChapterTask::new)
                    .find(|task| story_from(draft).is_some_and(|s| s.starts_with(&task.night())))
                    .unwrap();
                assert_eq!(material["required_beats"], json!(task.semantic_beats()));
                assert!(body_passed(&task.body_checks(story_from(draft).unwrap())));
                let quotes = [
                    task.transfer(),
                    task.plot_evidence().into(),
                    task.prior.unwrap_or("队伍带着受潮的旧海图初次集合").into(),
                ];
                let beats = task
                    .semantic_beats()
                    .into_iter()
                    .zip(quotes)
                    .map(|(beat, quote)| json!({"beat":beat,"covered":true,"draft_quote":quote}))
                    .collect::<Vec<_>>();
                observed.lock().unwrap()[task.n - 1][1] += 1;
                Relay::reply(
                    &mut stream,
                    &json!({"beat_coverage":beats,"findings":[]}).to_string(),
                )
                .await;
            } else {
                let messages = request["messages"].as_array().unwrap();
                let task = (1..=CHAPTERS)
                    .map(ChapterTask::new)
                    .find(|task| {
                        messages.iter().any(|m| {
                            m["content"].as_str().is_some_and(|s| {
                                s.starts_with(&format!(
                                    "连续长篇《雾灯远航》，撰写{}",
                                    task.night()
                                ))
                            })
                        })
                    })
                    .unwrap();
                let pack = messages
                    .iter()
                    .filter_map(|m| m["content"].as_str())
                    .filter_map(|text| text.split_once('\n'))
                    .filter_map(|(_, payload)| serde_json::from_str::<Value>(payload).ok())
                    .find(|v| v["dynamic_story_state"].is_object())
                    .expect("writing request omitted the dynamic state projection");
                if task.n > 1 {
                    // The prompt must receive the confirmed state and its actual
                    // source. Tool invocation itself remains optional.
                    assert!(pack["dynamic_story_state"]["latest"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|e| e["category"] == "item"
                            && e["name"] == "乌木匣"
                            && e["after"] == task.giver
                            && e["source_ref"] == format!("雾灯远航/{:03}.md", task.n - 1)));
                }
                observed.lock().unwrap()[task.n - 1][0] += 1;
                Relay::reply(&mut stream, &fixture_story(&task)).await;
            }
        }
    });
    let evaluation = evaluate_twenty_chapters(
        &endpoint,
        "synthetic-test-value",
        "deepseek-reasoner",
        EvaluationOptions {
            chapter_timeout: Duration::from_secs(12),
            total_timeout: Duration::from_secs(90),
            stop_on_check_failure: true,
        },
    );
    let report = tokio::select! {
        result = tokio::time::timeout(Duration::from_secs(95), evaluation)=>result.expect("loopback twenty-chapter evaluation timed out"),
        stopped = &mut server=>panic!("loopback server stopped unexpectedly: {stopped:?}"),
    };
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
    if report["all_passed"] != true {
        eprintln!(
            "Failed chapter: {}",
            report["chapters"].as_array().unwrap().last().unwrap()
        );
    }
    assert_complete(&report, true);
    assert_eq!(report["completed"], CHAPTERS);
    assert!(counts
        .lock()
        .unwrap()
        .iter()
        .all(|rounds| rounds[0] >= 1 && rounds[1] >= 1));
    assert!(report["total_tokens"]
        .as_u64()
        .is_some_and(|n| n >= CHAPTERS as u64 * 26));
    assert!(report["chapters"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["checks"]["applied_count"] == 4 && c["checks"]["source_bound"] == true));
}

#[tokio::test]
async fn state_confirmation_refuses_unreviewed_or_unsupported_body() {
    let book = Book::new();
    let task = ChapterTask::new(1);
    let raw = fixture_story(&task);
    let body = story_from(&raw).unwrap();
    fs::write(book.chapter(1), format!("# {}\n\n{body}\n", task.night())).unwrap();
    let refused = confirm_chapter_state(&book, &task, body, &json!({})).await;
    assert!(!refused.confirmed);
    assert_eq!(refused.reason, "semantic_review_not_passed");
    let false_clue = body.replace(task.plot_evidence(), "队伍没有核对银色纹章。");
    let metrics = json!({"semantic_review_status":"pass","semantic_review_score":100,
        "semantic_beats_total":3,"semantic_beats_covered":3});
    let refused = confirm_chapter_state(&book, &task, &false_clue, &metrics).await;
    assert!(!refused.confirmed);
    assert_eq!(refused.reason, "body_contract_failed");
    fs::write(book.chapter(1), "# 第01夜\n\n正文已修改。\n").unwrap();
    let refused = confirm_chapter_state(&book, &task, body, &metrics).await;
    assert_eq!(refused.reason, "reviewed_chapter_changed");
    assert!(!book.0.join("knowledge/state_delta_sync.json").exists());
    assert!(
        book.memory_before(2).dynamic_state(None, None, None, 40)["latest"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn longitudinal_schedule_chains_handoffs_stations_and_hooks() {
    for n in 1..=CHAPTERS {
        let task = ChapterTask::new(n);
        assert_ne!(task.giver, task.recipient);
        assert!(task.signal.chars().count() >= 3);
        assert_eq!(task.semantic_beats().len(), 3);
        assert!(body_passed(
            &task.body_checks(story_from(&fixture_story(&task)).unwrap())
        ));
        if n > 1 {
            assert_eq!(ChapterTask::new(n - 1).recipient, task.giver);
            assert_eq!(task.prior, Some(SIGNALS[n - 2]));
        } else {
            assert_eq!(task.prior, None);
        }
    }
}

#[test]
fn live_endpoint_rejects_unsafe_schemes_and_embedded_secrets() {
    assert_eq!(
        live_endpoint("https://relay.example/"),
        Ok("https://relay.example/v1".into())
    );
    assert!(live_endpoint("http://localhost:1234/v1").is_ok());
    for unsafe_url in [
        "ftp://localhost/v1",
        "http://relay.example/v1",
        "https://user:secret@relay.example/v1",
        "https://relay.example/v1?key=secret",
        "https://relay.example/v1#secret",
    ] {
        assert!(live_endpoint(unsafe_url).is_err());
    }
}

#[test]
#[should_panic(expected = "twenty-chapter writing run incomplete")]
fn non_strict_live_mode_still_requires_twenty_generated_chapters() {
    assert_complete(&json!({"generated_count":1,"confirmed_count":1}), false);
}
