use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tauri::Emitter;
use tokio::sync::watch;
#[cfg(test)]
use uuid::Uuid;

const AGENT_RUN_EVENT_NAME: &str = "agent-run-event";

#[derive(Clone, Default)]
pub struct AgentManager {
    registry: Arc<Mutex<HashMap<String, Arc<RunControl>>>>,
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
    pub event_type: String,
    pub payload: Value,
}

#[derive(Clone)]
pub struct AgentRunEmitter {
    sink: AgentEventSink,
    sequencer: AgentRunEventSequencer,
    emit_lock: Arc<Mutex<()>>,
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
        };
        guard.emitter = Some(emitter.clone());

        Ok((cancellation, emitter, guard))
    }

    fn register_run(&self, generation_id: String) -> Result<AgentRunGuard, String> {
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

        if registry.contains_key(&generation_id) {
            return Err(format!("Agent 运行 ID 已在使用: {generation_id}"));
        }

        registry.insert(generation_id.clone(), Arc::clone(&control));
        drop(registry);

        let guard = AgentRunGuard {
            manager: self.clone(),
            generation_id,
            cancellation: AgentCancellation { control },
            emitter: None,
            finished: false,
        };
        Ok(guard)
    }

    pub fn cancel_run(&self, generation_id: &str) -> bool {
        let control = self.lock_registry().get(generation_id).map(Arc::clone);

        match control {
            Some(control) => AgentCancellation { control }.cancel(),
            None => false,
        }
    }

    #[cfg(test)]
    pub fn active_run_count(&self) -> usize {
        self.lock_registry().len()
    }

    fn remove_run(&self, generation_id: &str, expected: &Arc<RunControl>) {
        let mut registry = self.lock_registry();
        let should_remove = registry
            .get(generation_id)
            .is_some_and(|current| Arc::ptr_eq(current, expected));
        if should_remove {
            registry.remove(generation_id);
        }
    }

    fn lock_registry(&self) -> MutexGuard<'_, HashMap<String, Arc<RunControl>>> {
        self.registry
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
        if let Some(emitter) = &self.emitter {
            let _ = emitter.emit("done", payload);
        }
        self.finished = true;
    }
}

impl Drop for AgentRunGuard {
    fn drop(&mut self) {
        if !self.finished {
            if let Some(emitter) = &self.emitter {
                let status = if self.cancellation.is_cancelled() {
                    "cancelled"
                } else {
                    "failed"
                };
                let _ = emitter.emit("done", serde_json::json!({ "status": status }));
            }
        }
        self.manager
            .remove_run(&self.generation_id, &self.cancellation.control);
    }
}

impl AgentRunEmitter {
    pub fn emit(&self, event_type: &str, payload: Value) -> Result<u64, String> {
        let _emit_guard = self
            .emit_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let event = self.sequencer.next_event(event_type, payload)?;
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

impl AgentRunEventSequencer {
    pub fn new(generation_id: impl Into<String>) -> Self {
        Self {
            generation_id: Arc::from(generation_id.into()),
            sequence: Arc::new(AtomicU64::new(0)),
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
    }

    #[test]
    fn generated_run_ids_are_distinct_and_nonempty() {
        let first = new_generation_id();
        let second = new_generation_id();

        assert!(!first.is_empty());
        assert_ne!(first, second);
    }
}
