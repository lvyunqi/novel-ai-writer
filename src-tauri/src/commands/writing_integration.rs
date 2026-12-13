//! End-to-end, opt-in-free checks of the production writing loop against a
//! loopback Chat Completions relay. All credentials and prose are synthetic.
use super::agent::{run_writing, WritingRequest};
use super::agent_runtime::{AgentManager, AgentRunEvent};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const DRAFT: &str = "<story>草稿尚未写完";
const STORY: &str = "<story>沈青屈指敲门，三短一长。门缝底下漏出的灯光刚照到她鞋尖，就被一双脚挡住了。她捏紧手里的船票，听见里面有人掀开木闩，却只把门推开了半寸。

“水闸不是落锁了吗？”那人把灯提起来。火苗被穿堂风压得贴住了灯罩，一小片黑烟顺着玻璃爬了上去。

她把船票塞进门缝，指着背面那道蓝印。门里的人拿拇指搓了两下，咦了一声。那印记在潮气里慢慢洇开，露出底下一枚浅浅的指纹。

屋后忽然传来缆绳绞动的声音。她一脚抵住门槛，抢回船票。那盏灯却已经递到了她手里，灯柄烫得她险些松手。</story>";

struct Book(PathBuf);

impl Book {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("writing-integration-{}", uuid::Uuid::new_v4()));
        let folder = root.join("chapters/第一卷");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("001.md"),
            "# 第一章\n\n沈青收下船票，渡口敲门暗号是三短一长。",
        )
        .unwrap();
        fs::write(folder.join("002.md"), "# 第二章\n\n本章旧稿不可见").unwrap();
        fs::write(
            folder.join("003.md"),
            "# 第三章\n\n沈青在渡口敲门，后文暗号已经改为紫砂鹤影。",
        )
        .unwrap();
        Self(root)
    }

    fn request(&self, relay: &Relay, model: &str) -> WritingRequest {
        WritingRequest {
            project_path: self.0.to_str().unwrap().to_owned(),
            endpoint: format!("http://{}/v1", relay.0.local_addr().unwrap()),
            api_key: "synthetic-test-value".into(),
            model: model.into(),
            system_prompt: "查阅原文后再按章节契约续写。".into(),
            user_prompt: "关键事件：沈青按渡口原有的敲门暗号敲门。".into(),
            temperature: Some(0.2),
            max_tokens: Some(1024),
            max_tool_rounds: Some(4),
            auto_revise: Some(true),
            resume_research: Some(true),
            skill_ids: None,
            volume_title: Some("第一卷".into()),
            volume_folder: Some("第一卷".into()),
            chapter_title: Some("第二章".into()),
            chapter_id: None,
            chapter_filename: Some("002.md".into()),
            chapter_index: Some(2),
            involved_characters: Some(vec!["沈青".into()]),
            confirmed_context_pack: Some(
                json!({"chapter_contract":{
                    "target_words":230,"required_beats":["敲门","门缝"]
                }})
                .to_string(),
            ),
            proxy_enabled: None,
            proxy_url: None,
            llm_debug_enabled: Some(false),
            llm_long_context_enabled: Some(false),
        }
    }

    fn checkpoints(&self) -> Vec<PathBuf> {
        fs::read_dir(self.0.join(".agent/checkpoints"))
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().path())
            .collect()
    }
}

impl Drop for Book {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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
        let body = loop {
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0 && bytes.len() < 1_000_000);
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
                    break serde_json::from_slice::<Value>(&bytes[i + 4..i + 4 + len]).unwrap();
                }
            }
        };
        let messages = body["messages"].to_string();
        assert!(!messages.contains("本章旧稿不可见"));
        assert!(!messages.contains("紫砂鹤影"));
        (stream, body)
    }

    async fn reply(&self, delta: Value) -> Value {
        let (mut stream, body) = self.accept().await;
        let finish = if delta["tool_calls"].is_array() {
            "tool_calls"
        } else {
            "stop"
        };
        let event =
            json!({"choices":[{"delta":delta,"finish_reason":finish}],"usage":{"total_tokens":13}});
        let response = format!("data: {event}\n\ndata: [DONE]\n\n");
        let wire=format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len());
        stream.write_all(wire.as_bytes()).await.unwrap();
        body
    }

    async fn research(&self) {
        let search = self
            .reply(tool_call(
                "search_novel_text",
                json!({"query":"渡口 敲门 暗号","limit":4}),
            ))
            .await;
        assert!(search["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "search_novel_text"));
        let finish = self
            .reply(tool_call(
                "finish_research",
                json!({"summary":"按渡口约定敲门","sources":["第一卷/001.md:3-3"]}),
            ))
            .await;
        assert!(finish["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["function"]["name"] == "finish_research"));
        assert!(finish["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["role"] == "tool" && m["content"].as_str().unwrap().contains("三短一长")));
    }
}

fn tool_call(name: &str, args: Value) -> Value {
    json!({"tool_calls":[{"index":0,"id":format!("call_{name}"),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]})
}

fn assert_completed(events: &[AgentRunEvent]) -> &Value {
    let tokens = events
        .iter()
        .filter(|e| e.event_type == "token")
        .map(|e| e.payload.as_str().unwrap())
        .collect::<String>();
    assert_eq!(tokens, STORY);
    assert_eq!(events.iter().filter(|e| e.event_type == "done").count(), 1);
    let done = events.last().unwrap();
    assert_eq!(done.event_type, "done");
    assert_eq!(done.payload["status"], "completed");
    let metrics = &done.payload["metrics"];
    assert_eq!(metrics["search_status"], "found");
    metrics
}

async fn complete(relay: &Relay, book: &Book, model: &str, revise: bool) -> Value {
    let manager = AgentManager::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let control = manager
        .start_headless_run("complete".into(), events.clone())
        .unwrap();
    let server = async {
        if revise {
            relay.research().await;
            let draft = relay.reply(json!({"content":DRAFT})).await;
            assert!(draft.get("tools").is_none());
            assert!(draft["messages"].to_string().contains("三短一长"));
        }
        let final_request = relay.reply(json!({"content":STORY})).await;
        assert!(final_request.get("tools").is_none());
        assert!(final_request["messages"].to_string().contains(if revise {
            DRAFT
        } else {
            "三短一长"
        }));
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            run_writing(None, control, book.request(relay, model)),
            server
        )
    })
    .await
    .expect("writing loop did not use the expected HTTP rounds");
    let result = result.unwrap();
    assert!(result.success, "{:?}", result.error);
    assert_eq!(result.data.as_deref(), Some(STORY));
    assert_eq!(manager.active_run_count(), 0);
    assert!(book.checkpoints().is_empty());
    let captured = events.lock().unwrap();
    assert_completed(&captured).clone()
}

#[tokio::test]
async fn verified_research_repairs_once_and_only_streams_the_chosen_draft() {
    let metrics = complete(&Relay::new().await, &Book::new(), "mock", true).await;
    assert_eq!(metrics["total_tokens"], 52);
    assert_eq!(metrics["revision_attempted"], true);
    assert_eq!(metrics["revised"], true);
    assert_eq!(metrics["missing_beats"], 0);
    assert_eq!(metrics["automatic_search"], false);
    assert_eq!(
        metrics["tool_names"],
        json!(["search_novel_text", "finish_research"])
    );
    assert_eq!(metrics["tool_results"], json!([true, true]));
    assert_eq!(metrics["finish_accepted"], true);
    assert_eq!(metrics["research_rounds"], 2);
    assert_eq!(metrics["resumed"], false);
}

#[tokio::test]
async fn unsupported_tools_still_use_backend_retrieval_and_direct_drafting() {
    let metrics = complete(
        &Relay::new().await,
        &Book::new(),
        "deepseek-reasoner",
        false,
    )
    .await;
    assert_eq!(metrics["total_tokens"], 13);
    assert_eq!(metrics["automatic_search"], true);
    assert_eq!(metrics["revision_attempted"], false);
    assert_eq!(metrics["research_rounds"], 0);
    assert_eq!(metrics["resumed"], false);
}

#[tokio::test]
async fn cancelled_draft_resumes_verified_sources_without_repeating_research() {
    let relay = Relay::new().await;
    let book = Book::new();
    let manager = AgentManager::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let control = manager
        .start_headless_run("interrupt".into(), events.clone())
        .unwrap();
    let server = async {
        relay.research().await;
        let (pending, draft) = relay.accept().await;
        assert!(draft.get("tools").is_none());
        assert!(manager.cancel_run("interrupt"));
        pending
    };
    let (cancelled, pending) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(
            run_writing(None, control, book.request(&relay, "mock")),
            server
        )
    })
    .await
    .expect("cancellation did not interrupt drafting");
    drop(pending);
    assert!(!cancelled.unwrap().success);
    assert_eq!(manager.active_run_count(), 0);
    assert_eq!(
        events.lock().unwrap().last().unwrap().payload["status"],
        "cancelled"
    );
    let files = book.checkpoints();
    assert_eq!(files.len(), 1);
    let checkpoint = fs::read_to_string(&files[0]).unwrap();
    for private in [
        "synthetic-test-value",
        "三短一长",
        "按渡口约定敲门",
        "关键事件",
    ] {
        assert!(!checkpoint.contains(private));
    }
    let metrics = complete(&relay, &book, "mock", false).await;
    assert_eq!(metrics["resumed"], true);
    assert_eq!(metrics["automatic_search"], false);
    assert_eq!(metrics["research_rounds"], 0);
    assert_eq!(metrics["total_tokens"], 13);
}
