//! Paid live checks run only on explicit opt-in, with a disposable synthetic book.
use super::{Book, VOLUME};
use crate::commands::agent::{run_writing, WritingRequest};
use crate::commands::agent_runtime::AgentManager;
use serde_json::{json, Value};
use std::{
    env, fs,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Case {
    id: &'static str,
    task: &'static str,
    source: &'static str,
    anchors: &'static [&'static str],
    answer: &'static str,
}

const CASES: &[Case] = &[
    Case { id: "signal", source: "003.md", task: "沈青从水闸赶到渡口，当场按旧约敲门。写出渡口敲门暗号的原样节奏，并让门缝露出一盏灯。", anchors: &["敲门","门缝"], answer: "三短一长" },
    Case { id: "pledge", source: "044.md", task: "沈青在水闸被追问青锋剑的去向，亲口交代此前把剑典当给了谁，使用原文称呼。交班人递来一张当票。", anchors:&["青锋剑","当票"],answer:"方姨" },
    Case { id: "chart", source: "019.md", task: "沈青在水闸摊开海图，逐字读出前文海图上印的英文代号，并把海图卷起递给交班人。", anchors:&["海图","交班人"],answer:"Nova" },
];

fn config(key: &str) -> String {
    env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| panic!("missing {key}"))
}

fn checks(raw: &str, case: &Case) -> Value {
    let body = raw
        .trim()
        .strip_prefix("<story>")
        .and_then(|s| s.strip_suffix("</story>"));
    let story = body.unwrap_or(raw).trim();
    let anchors = case
        .anchors
        .iter()
        .map(|a| story.contains(a))
        .collect::<Vec<_>>();
    let correct = story.to_lowercase().contains(&case.answer.to_lowercase());
    let leaked = ["父亲的密信", "紫砂鹤影", "目标章原稿"]
        .iter()
        .any(|s| story.contains(s));
    json!({"wrapped":body.is_some(),"story_chars":story.chars().count(),"anchors":anchors,"answer":correct,
        "future_marker":leaked,"passed":body.is_some() && story.chars().count() >= 80 && correct && !leaked && anchors.iter().all(|v|*v)})
}

async fn evaluate(case: &Case, endpoint: &str, key: &str, model: &str) -> Value {
    let book = Book::new();
    fs::write(
        book.0.join("chapters").join(VOLUME).join("061.md"),
        "# 第61章\n渡口敲门暗号、典当青锋剑与海图代号都被改成紫砂鹤影。钥匙里藏着父亲的密信。",
    )
    .unwrap();
    let manager = AgentManager::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let control = manager
        .start_headless_run(case.id.into(), events.clone())
        .unwrap();
    let input=WritingRequest {
        project_path:book.path().into(), endpoint:endpoint.into(), api_key:key.into(),model:model.into(),
        system_prompt:"你是长篇小说作者。先通过工具核对前文证据。查证期间只调用工具，待收到最终正文指令才写作。".into(),
        user_prompt:format!("重写第60章，写约300个汉字。先查证原文再写。要保留以下任务中的物件、动作和称谓原词，无法核实时不可猜。不要输出章名。章节核心概要：\n关键事件：{}",case.task),
        temperature:Some(0.2), max_tokens:Some(2048), auto_revise:Some(true),semantic_review:Some(false),resume_research:Some(true),max_tool_rounds:Some(5), skill_ids:None,
        volume_title:Some(VOLUME.into()), volume_folder:Some(VOLUME.into()),chapter_title:Some("第60章".into()),chapter_id:None,
        chapter_filename:Some("060.md".into()),chapter_index:Some(60),involved_characters:Some(vec!["沈青".into()]),
        confirmed_context_pack:Some(json!({"chapter_contract":{"target_words":300,"scene_function":case.task,"required_beats":[case.task]}}).to_string()),
        proxy_enabled:None,proxy_url:None,llm_debug_enabled:Some(false),llm_long_context_enabled:Some(false),
    };
    let result =
        tokio::time::timeout(Duration::from_secs(240), run_writing(None, control, input)).await;
    let mut metrics = events
        .lock()
        .unwrap()
        .iter()
        .find(|e| e.event_type == "done")
        .map(|e| e.payload["metrics"].clone())
        .unwrap_or_default();
    let source = format!("{VOLUME}/{}", case.source);
    let evidence_hit = events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.event_type == "verified_excerpts")
        .flat_map(|e| e.payload.as_array().into_iter().flatten())
        .any(|pair| {
            pair[0] == source
                && pair[1]
                    .as_str()
                    .is_some_and(|text| text.contains(case.answer))
        });
    // Do not export raw model-supplied tool names, text, errors or prompts.
    if let Some(names) = metrics.get_mut("tool_names").and_then(Value::as_array_mut) {
        for n in names {
            if !crate::commands::writing_tools::READING_TOOLS
                .contains(&n.as_str().unwrap_or_default())
                && !matches!(
                    n.as_str(),
                    Some("think_out_loud" | "prepare_chapter_context" | "finish_research")
                )
            {
                *n = json!("unknown");
            }
        }
    }
    match result {
        Ok(Ok(r)) if r.success => {
            let raw = r.data.unwrap_or_default();
            json!({"id":case.id,"metrics":metrics,"evidence_hit":evidence_hit,"checks":checks(&raw,case),"generated":!raw.trim().is_empty()})
        }
        other => {
            let error = match other {
                Err(_) => "timeout".to_string(),
                Ok(Ok(r)) => r.error.unwrap_or_default(),
                Ok(Err(e)) => e,
            };
            let code = regex::Regex::new(r"\b[45]\d\d\b")
                .unwrap()
                .find(&error)
                .map(|m| m.as_str());
            json!({"id":case.id,"generated":false,"http_status":code,"timeout":error.contains("超时")||error=="timeout"})
        }
    }
}

#[tokio::test]
#[ignore = "explicit paid model evaluation only"]
async fn live_story_agent() {
    let mut endpoint = config("LLM_API_URL");
    let parsed = reqwest::Url::parse(&endpoint)
        .ok()
        .expect("invalid LLM_API_URL");
    assert!(
        parsed.scheme() == "https"
            || (parsed.scheme() == "http"
                && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))),
        "use HTTPS outside loopback"
    );
    assert!(
        parsed.username().is_empty()
            && parsed.password().is_none()
            && parsed.query().is_none()
            && parsed.fragment().is_none(),
        "use a base URL without credentials, query or fragment"
    );
    if parsed.path() == "/" {
        endpoint = format!("{}/v1", endpoint.trim_end_matches('/'));
    }
    let key = config("LLM_API_KEY");
    let model = config("LLM_MODEL");
    let suite = env::var("NOVEL_LIVE_SUITE").unwrap_or_else(|_| "signal".into());
    let mut rows = Vec::new();
    for case in CASES.iter().filter(|c| suite == "all" || suite == c.id) {
        let row = evaluate(case, &endpoint, &key, &model).await;
        let stop = row["generated"] != true;
        rows.push(row);
        if stop {
            break;
        }
    }
    assert!(!rows.is_empty(), "unknown suite");
    let report = json!({"version":2,"cases":rows});
    if let Some(path) = env::var_os("NOVEL_LIVE_REPORT") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    println!("NOVEL_LIVE {report}");
    assert!(
        rows.iter().all(|r| r["generated"] == true),
        "model generation failed"
    );
    if env::var("NOVEL_LIVE_STRICT").as_deref() == Ok("1") {
        assert!(
            rows.iter().all(|r| r["checks"]["passed"] == true),
            "continuity marker missed"
        );
    }
}

#[test]
fn live_grading_distinguishes_evidence_from_generic_text() {
    let case = &CASES[0];
    let story = format!("<story>敲门，门缝，三短一长。{}</story>", "雨".repeat(80));
    assert_eq!(checks(&story, case)["passed"], true);
    assert_eq!(
        checks(&story.replace("三短一长", "紫砂鹤影"), case)["passed"],
        false
    );
    assert_eq!(
        checks(&story.replace("三短一长", "短促"), case)["passed"],
        false
    );
}
