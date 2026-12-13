use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::Emitter;
use tauri::State;
use tokio::sync::watch;
#[cfg(test)]
use uuid::Uuid;

const AGENT_RUN_EVENT_NAME: &str = "agent-run-event";
const MAX_EVENTS_PER_RUN: usize = 2_000;
const MAX_RETAINED_RUNS: usize = 128;

#[derive(Clone, Default)]
pub struct AgentManager {
    runs: Arc<Mutex<RunRegistry>>,
}

// A snapshot and its replay tail advance together. The event sink is called
// after releasing this lock, so a slow WebView cannot block other chapters.
#[derive(Default)]
struct RunRegistry {
    records: HashMap<String, RunRecord>,
    finished: VecDeque<String>,
}

struct RunRecord {
    control: Arc<RunControl>,
    snapshot: AgentRunSnapshot,
    events: VecDeque<AgentRunEvent>,
}

struct RunControl {
    cancelled: watch::Sender<bool>,
}

#[derive(Clone)]
pub struct AgentCancellation {
    control: Arc<RunControl>,
}

pub struct AgentRunGuard {
    manager: AgentManager,
    generation_id: String,
    cancellation: AgentCancellation,
    emitter: Option<AgentRunEmitter>,
    finished: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AgentRunEvent {
    pub generation_id: String,
    pub sequence: u64,
    pub elapsed_ms: u64,
    pub event_type: String,
    pub payload: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AgentRunSnapshot {
    pub generation_id: String,
    pub status: String,
    pub last_sequence: u64,
    pub first_sequence: u64,
    pub cancelled: bool,
    pub started_at_ms: u64,
    pub finished_at_ms: Option<u64>,
}

#[derive(Clone)]
pub struct AgentRunEmitter {
    sink: AgentEventSink,
    sequencer: AgentRunEventSequencer,
    emit_lock: Arc<Mutex<()>>,
    manager: AgentManager,
    control: Arc<RunControl>,
}

#[derive(Clone)]
enum AgentEventSink {
    App(tauri::AppHandle),
    #[cfg(test)]
    Memory(Arc<Mutex<Vec<AgentRunEvent>>>),
}

#[derive(Clone)]
pub struct AgentRunEventSequencer {
    generation_id: Arc<str>,
    sequence: Arc<AtomicU64>,
    started: Instant,
}

#[cfg(test)]
pub fn new_generation_id() -> String {
    Uuid::new_v4().to_string()
}

impl AgentManager {
    pub fn start_run(
        &self,
        app: tauri::AppHandle,
        generation_id: String,
    ) -> Result<(AgentCancellation, AgentRunEmitter, AgentRunGuard), String> {
        self.start_with_sink(AgentEventSink::App(app), generation_id)
    }

    #[cfg(test)]
    pub fn start_headless_run(
        &self,
        generation_id: String,
        events: Arc<Mutex<Vec<AgentRunEvent>>>,
    ) -> Result<(AgentCancellation, AgentRunEmitter, AgentRunGuard), String> {
        self.start_with_sink(AgentEventSink::Memory(events), generation_id)
    }

    fn start_with_sink(
        &self,
        sink: AgentEventSink,
        generation_id: String,
    ) -> Result<(AgentCancellation, AgentRunEmitter, AgentRunGuard), String> {
        let mut guard = self.register_run(generation_id)?;
        let cancellation = guard.cancellation();
        let emitter = AgentRunEmitter {
            sink,
            sequencer: AgentRunEventSequencer::new(guard.generation_id.clone()),
            emit_lock: Arc::new(Mutex::new(())),
            manager: self.clone(),
            control: Arc::clone(&cancellation.control),
        };
        guard.emitter = Some(emitter.clone());

        Ok((cancellation, emitter, guard))
    }

    pub(super) fn register_run(&self, generation_id: String) -> Result<AgentRunGuard, String> {
        if generation_id.is_empty()
            || generation_id.len() > 64
            || !generation_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err("generation_id 格式无效".to_string());
        }

        let (cancelled, _) = watch::channel(false);
        let control = Arc::new(RunControl { cancelled });
        let mut registry = self.lock_registry();
        if registry.records.contains_key(&generation_id) {
            return Err(format!("Agent 运行 ID 已在使用: {generation_id}"));
        }
        registry.records.insert(
            generation_id.clone(),
            RunRecord {
                control: Arc::clone(&control),
                snapshot: AgentRunSnapshot {
                    generation_id: generation_id.clone(),
                    status: "running".to_string(),
                    first_sequence: 0,
                    last_sequence: 0,
                    cancelled: false,
                    started_at_ms: now_ms(),
                    finished_at_ms: None,
                },
                events: VecDeque::new(),
            },
        );
        Ok(AgentRunGuard {
            manager: self.clone(),
            generation_id,
            cancellation: AgentCancellation { control },
            emitter: None,
            finished: false,
        })
    }

    pub fn cancel_run(&self, generation_id: &str) -> bool {
        let mut registry = self.lock_registry();
        let Some(record) = registry.records.get_mut(generation_id) else {
            return false;
        };
        if record.snapshot.finished_at_ms.is_some() {
            return false;
        }
        let cancellation = AgentCancellation {
            control: Arc::clone(&record.control),
        };
        record.snapshot.cancelled = true;
        // Still running until the worker acknowledges cancellation and emits done.
        cancellation.cancel()
    }

    pub fn run_snapshot(&self, generation_id: &str) -> Option<AgentRunSnapshot> {
        self.lock_registry()
            .records
            .get(generation_id)
            .map(|run| run.snapshot.clone())
    }

    pub fn run_events(
        &self,
        generation_id: &str,
        after_sequence: u64,
        limit: usize,
    ) -> Vec<AgentRunEvent> {
        self.lock_registry()
            .records
            .get(generation_id)
            .map(|run| {
                run.events
                    .iter()
                    .filter(|event| event.sequence > after_sequence)
                    .take(limit.min(1_000))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub fn active_run_count(&self) -> usize {
        self.lock_registry()
            .records
            .values()
            .filter(|run| run.snapshot.finished_at_ms.is_none())
            .count()
    }

    fn lock_registry(&self) -> MutexGuard<'_, RunRegistry> {
        self.runs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl AgentCancellation {
    pub fn is_cancelled(&self) -> bool {
        *self.control.cancelled.borrow()
    }

    pub fn cancel(&self) -> bool {
        !self.control.cancelled.send_replace(true)
    }

    pub async fn cancelled(&self) {
        let mut receiver = self.control.cancelled.subscribe();
        loop {
            if *receiver.borrow() {
                return;
            }
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }
}

impl AgentRunGuard {
    pub fn cancellation(&self) -> AgentCancellation {
        self.cancellation.clone()
    }

    pub fn finish(&mut self, payload: Value) {
        if self.finished {
            return;
        }
        if let Some(emitter) = &self.emitter {
            let _ = emitter.emit("done", payload);
        } else {
            self.manager
                .lock_registry()
                .records
                .remove(&self.generation_id);
        }
        self.finished = true;
    }
}

impl Drop for AgentRunGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.finish(serde_json::json!({ "status": "failed" }));
        }
    }
}

impl AgentRunEmitter {
    pub fn emit(&self, event_type: &str, mut payload: Value) -> Result<u64, String> {
        let _emit_guard = self
            .emit_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let event = {
            let mut registry = self.manager.lock_registry();
            let id = self.sequencer.generation_id.as_ref();
            let record = registry
                .records
                .get_mut(id)
                .filter(|run| {
                    Arc::ptr_eq(&run.control, &self.control)
                        && run.snapshot.finished_at_ms.is_none()
                })
                .ok_or_else(|| "Agent 任务已结束".to_owned())?;

            // Never forward or retain provider reasoning text. A single phase
            // marker per consecutive burst is enough for the activity view.
            if event_type == "reasoning" {
                if record
                    .events
                    .back()
                    .is_some_and(|last| last.event_type == "reasoning")
                {
                    return Ok(record.snapshot.last_sequence);
                }
                payload = Value::from("");
            }
            if event_type == "done" {
                if *record.control.cancelled.borrow() {
                    payload = serde_json::json!({ "status": "cancelled" });
                }
                let status = match payload["status"].as_str() {
                    Some("completed") => "completed",
                    Some("cancelled") => "cancelled",
                    _ => "failed",
                };
                record.snapshot.status = status.to_owned();
                record.snapshot.cancelled = status == "cancelled";
                record.snapshot.finished_at_ms = Some(now_ms());
            }

            let event = self.sequencer.next_event(event_type, payload)?;
            record.snapshot.last_sequence = event.sequence;
            record.events.push_back(event.clone());
            if record.events.len() > MAX_EVENTS_PER_RUN {
                record.events.pop_front();
            }
            record.snapshot.first_sequence = record.events.front().unwrap().sequence;
            if event_type == "done" {
                registry.finished.push_back(id.to_owned());
                if registry.finished.len() > MAX_RETAINED_RUNS {
                    if let Some(old) = registry.finished.pop_front() {
                        registry.records.remove(&old);
                    }
                }
            }
            event
        };
        let sequence = event.sequence;
        match &self.sink {
            AgentEventSink::App(app) => app
                .emit(AGENT_RUN_EVENT_NAME, event)
                .map_err(|error| format!("发送 Agent 运行事件失败: {error}"))?,
            #[cfg(test)]
            AgentEventSink::Memory(events) => events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(event),
        }
        Ok(sequence)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[tauri::command]
pub fn get_agent_run_snapshot(
    manager: State<'_, AgentManager>,
    generation_id: String,
) -> Result<Option<AgentRunSnapshot>, String> {
    Ok(manager.run_snapshot(&generation_id))
}

#[tauri::command]
pub fn get_agent_run_events(
    manager: State<'_, AgentManager>,
    generation_id: String,
    after_sequence: Option<u64>,
    limit: Option<usize>,
) -> Result<Vec<AgentRunEvent>, String> {
    Ok(manager.run_events(
        &generation_id,
        after_sequence.unwrap_or_default(),
        limit.unwrap_or(250),
    ))
}

#[tauri::command]
pub fn cancel_agent_run(
    manager: State<'_, AgentManager>,
    generation_id: String,
) -> Result<bool, String> {
    Ok(manager.cancel_run(&generation_id))
}

impl AgentRunEventSequencer {
    pub fn new(generation_id: impl Into<String>) -> Self {
        Self {
            generation_id: Arc::from(generation_id.into()),
            sequence: Arc::new(AtomicU64::new(0)),
            started: Instant::now(),
        }
    }

    pub fn next_event<T: Serialize>(
        &self,
        event_type: &str,
        payload: T,
    ) -> Result<AgentRunEvent, String> {
        let payload = serde_json::to_value(payload)
            .map_err(|error| format!("序列化 Agent 事件失败: {error}"))?;
        let sequence = self.sequence.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(AgentRunEvent {
            generation_id: self.generation_id.to_string(),
            sequence,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            event_type: event_type.to_string(),
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn cancellation_wakes_existing_and_late_waiters() {
        let manager = AgentManager::default();
        let run = manager
            .register_run("run-a".to_string())
            .expect("register run");
        let cancellation = run.cancellation();
        let waiter_cancellation = cancellation.clone();
        let waiter = tokio::spawn(async move {
            waiter_cancellation.cancelled().await;
        });

        assert!(manager.cancel_run("run-a"));
        assert!(tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("existing waiter should wake")
            .is_ok());

        assert!(cancellation.is_cancelled());
        tokio::time::timeout(Duration::from_secs(1), cancellation.cancelled())
            .await
            .expect("late waiter should observe cancellation immediately");
        assert!(!manager.cancel_run("run-a"));
    }

    #[test]
    fn dropping_run_guard_removes_only_its_registry_entry() {
        let manager = AgentManager::default();
        let run = manager
            .register_run("run-a".to_string())
            .expect("register run");
        assert_eq!(manager.active_run_count(), 1);

        drop(run);

        assert_eq!(manager.active_run_count(), 0);
        assert!(!manager.cancel_run("run-a"));
    }

    #[test]
    fn duplicate_run_ids_are_rejected_without_replacing_active_run() {
        let manager = AgentManager::default();
        let run = manager
            .register_run("run-a".to_string())
            .expect("register first run");

        assert!(manager.register_run("run-a".to_string()).is_err());
        assert_eq!(manager.active_run_count(), 1);
        assert!(!run.cancellation().is_cancelled());
    }

    #[test]
    fn event_envelopes_have_run_id_and_monotonic_sequence() {
        let sequencer = AgentRunEventSequencer::new("run-a");
        let first = sequencer
            .next_event("action", "reading context")
            .expect("serialize first event");
        let second = sequencer
            .next_event("token", "hello")
            .expect("serialize second event");

        assert_eq!(first.generation_id, "run-a");
        assert_eq!(first.sequence, 1);
        assert_eq!(first.event_type, "action");
        assert_eq!(first.payload, Value::String("reading context".to_string()));
        assert_eq!(second.generation_id, "run-a");
        assert_eq!(second.sequence, 2);
        assert_eq!(second.event_type, "token");
        assert_eq!(second.payload, Value::String("hello".to_string()));
    }

    #[test]
    fn headless_run_retains_event_order_and_cancellation() {
        let manager = AgentManager::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (cancel, emitter, guard) = manager
            .start_headless_run("test".into(), events.clone())
            .unwrap();
        emitter.emit("started", Value::Null).unwrap();
        emitter.clone().emit("token", Value::from("雾")).unwrap();
        assert!(manager.cancel_run("test"));
        assert!(cancel.is_cancelled());
        drop(guard);
        assert_eq!(manager.active_run_count(), 0);
        let captured = events.lock().unwrap();
        assert_eq!(captured.len(), 3);
        assert_eq!(captured[0].sequence, 1);
        assert_eq!(captured[1].payload, "雾");
        assert_eq!(captured[2].event_type, "done");
        assert_eq!(captured[2].sequence, 3);
        assert_eq!(captured[2].payload["status"], "cancelled");
        let snapshot = manager.run_snapshot("test").expect("snapshot retained");
        assert_eq!(snapshot.status, "cancelled");
        assert_eq!(snapshot.last_sequence, 3);
        assert_eq!(manager.run_events("test", 1, 10).len(), 2);
    }

    #[test]
    fn completed_run_snapshot_is_replayable_after_guard_drop() {
        let manager = AgentManager::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (_cancel, emitter, mut guard) = manager
            .start_headless_run("complete".into(), events)
            .unwrap();
        emitter.emit("started", Value::Null).unwrap();
        guard.finish(serde_json::json!({ "status": "completed" }));
        let snapshot = manager.run_snapshot("complete").expect("snapshot retained");
        assert_eq!(snapshot.status, "completed");
        assert_eq!(snapshot.last_sequence, 2);
        assert!(snapshot.finished_at_ms.is_some());
        assert_eq!(manager.run_events("complete", 1, 1)[0].event_type, "done");
    }

    #[test]
    fn failed_run_remains_failed_and_rejects_late_updates() {
        let manager = AgentManager::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (_, emitter, mut guard) = manager.start_headless_run("failed".into(), events).unwrap();
        guard.finish(serde_json::json!({ "status": "failed", "error": "failure" }));
        guard.finish(serde_json::json!({ "status": "completed" }));
        assert!(!manager.cancel_run("failed"));
        assert!(emitter.emit("token", Value::from("late")).is_err());
        assert_eq!(manager.run_snapshot("failed").unwrap().status, "failed");
        assert_eq!(manager.run_events("failed", 0, 100).len(), 1);
        assert!(manager.register_run("failed".into()).is_err());
    }

    #[test]
    fn reasoning_is_only_a_coalesced_phase_marker_in_live_and_replay_events() {
        let manager = AgentManager::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (_, emitter, _guard) = manager
            .start_headless_run("phase".into(), events.clone())
            .unwrap();
        for _ in 0..20 {
            emitter.emit("reasoning", Value::from("hidden")).unwrap();
        }
        let replay = manager.run_events("phase", 0, 10);
        assert_eq!(replay.len(), 1);
        assert_eq!(replay[0].payload, "");
        assert_eq!(replay, *events.lock().unwrap());
    }

    #[test]
    fn replay_trims_old_events_and_completed_runs_without_evicting_active_runs() {
        let manager = AgentManager::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let (_, emitter, _guard) = manager
            .start_headless_run("active".into(), events.clone())
            .unwrap();
        for _ in 0..=MAX_EVENTS_PER_RUN {
            emitter.emit("action", Value::Null).unwrap();
        }
        let snapshot = manager.run_snapshot("active").unwrap();
        assert_eq!(snapshot.first_sequence, 2);
        assert_eq!(manager.run_events("active", 0, 1)[0].sequence, 2);
        assert_eq!(manager.run_events("active", 0, usize::MAX).len(), 1_000);
        for n in 0..=MAX_RETAINED_RUNS {
            let (_, _, guard) = manager
                .start_headless_run(format!("run-{n}"), events.clone())
                .unwrap();
            drop(guard);
        }
        assert_eq!(manager.active_run_count(), 1);
        assert!(manager.run_snapshot("run-0").is_none());
        assert!(manager.run_snapshot("run-1").is_some());
        assert_eq!(manager.run_snapshot("active").unwrap(), snapshot);
    }

    #[test]
    fn generated_run_ids_are_distinct_and_nonempty() {
        let first = new_generation_id();
        let second = new_generation_id();

        assert!(!first.is_empty());
        assert_ne!(first, second);
    }
}
