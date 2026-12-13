import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { useAppStore, type AppRunRecord } from '../store';
import { getAgentRunEvents, getAgentRunSnapshot, type AgentRunEvent, type GenericResult } from './api';
import { completedAgentStory } from './writingPrompt';
import { flushDraft, makeDraftKey, queueDraft, readDraft, useDrafts } from './drafts';

const owned = new Set<string>();
const current = (id: string) => useAppStore.getState().agentRuns[id];
const update = (id: string, patch: Partial<AppRunRecord>) => useAppStore.getState().updateAgentRun(id, patch);

export function chapterRun(runs: Record<string, AppRunRecord>, project: string | null, chapter?: string) {
    if (!project || !chapter) return;
    // An older task may finish after a new one began. Never select by updatedAt.
    return Object.values(runs).filter(run => run.projectPath === project && run.chapterId === chapter)
        .sort((a, b) => (b.startOrder ?? 0) - (a.startOrder ?? 0) || b.startedAt.localeCompare(a.startedAt))[0];
}

// The command result, not the last preview, decides whether a local draft exists.
// Done may arrive before invoke resolves. Keep the editor locked across that gap.
export function eventPatch(run: AppRunRecord, event: AgentRunEvent): Partial<AppRunRecord> | undefined {
    if (run.status !== 'running' || run.generationId !== event.generation_id || event.sequence <= run.sequence) return;
    const patch: Partial<AppRunRecord> = { sequence: event.sequence };
    if (event.event_type === 'started') patch.stage = 'context';
    if (event.event_type === 'reasoning') patch.stage = 'thinking';
    if (event.event_type === 'token') patch.stage = 'validating';
    if (event.event_type === 'action' && typeof event.payload === 'string') {
        const action = event.payload.slice(0, 240);
        patch.actions = [...run.actions, action].slice(-40);
        patch.lastActionMs = event.elapsed_ms;
        patch.stage = 'action';
    }
    if (event.event_type === 'done' && event.payload && typeof event.payload === 'object') {
        patch.stage = event.payload.status === 'completed' ? 'validating'
            : event.payload.status === 'cancelled' ? 'cancelled' : 'failed';
        patch.metrics = event.payload.metrics;
    }
    return patch;
}

function acceptEvent(event: AgentRunEvent) {
    const run = current(event.generation_id);
    const patch = run && eventPatch(run, event);
    if (patch) update(event.generation_id, patch);
}

function finish(id: string, status: AppRunRecord['status'], error?: string) {
    if (current(id)?.status === 'running') update(id, { status, stage: status, error });
}

async function acceptResult(id: string, result: GenericResult) {
    const run = current(id);
    if (!run?.projectPath || !run.chapterId || run.status !== 'running') return;
    const cancelled = run.stage === 'cancelled' || result.error === '生成已取消';
    const story = completedAgentStory(result, cancelled || run.stage === 'failed');
    if (!story || !run.baseRevision) {
        finish(id, cancelled ? 'cancelled' : 'failed', cancelled ? undefined : result.error || '未收到完整正文');
        return;
    }
    const key = makeDraftKey(run.projectPath, run.chapterId);
    const existing = await readDraft(key);
    if (current(id)?.status !== 'running') return;
    if (existing?.generationId !== id) {
        if (existing?.id !== run.baseDraftId || chapterRun(useAppStore.getState().agentRuns, run.projectPath, run.chapterId)?.generationId !== id) {
            finish(id, 'interrupted', '草稿已更改，已保留较新的编辑稿。');
            return;
        }
        queueDraft(key, story, run.baseRevision, id);
    }
    await flushDraft(key);
    const stored = useDrafts.getState()[key];
    if (stored?.draft?.generationId !== id) {
        finish(id, 'interrupted', '草稿已更改，已保留较新的编辑稿。');
        return;
    }
    finish(id, stored.status === 'saved' ? 'completed' : 'unsaved');
    return story;
}

async function replay(id: string, recover: boolean) {
    const snapshot = await getAgentRunSnapshot(id);
    if (current(id)?.status !== 'running') return;
    if (!snapshot) {
        if (recover && !owned.has(id)) {
            const run = current(id);
            const draft = run.projectPath && run.chapterId && await readDraft(makeDraftKey(run.projectPath, run.chapterId));
            finish(id, draft && draft.generationId === id ? 'completed' : 'interrupted');
        }
        return;
    }
    const recoverStory = recover && !owned.has(id) && snapshot.status === 'completed';
    let cursor = recoverStory ? 0 : current(id).sequence;
    let text = '';
    while (cursor < snapshot.last_sequence) {
        const events = await getAgentRunEvents(id, cursor);
        if (!events.length || events[0].sequence <= cursor) break;
        for (const event of events) {
            if (event.generation_id !== id) throw new Error('任务标识不一致');
            if (recoverStory && event.event_type === 'token' && typeof event.payload === 'string') text += event.payload;
            acceptEvent(event);
            cursor = event.sequence;
        }
    }
    if (recoverStory && cursor !== snapshot.last_sequence) finish(id, 'interrupted');
    else if (recoverStory) await acceptResult(id, { success: true, data: text });
    else if (recover && !owned.has(id) && snapshot.status !== 'running') finish(id, snapshot.status);
}

export async function runWritingCommand(id: string, args: Record<string, unknown>) {
    owned.add(id);
    try {
        const result = await invoke<GenericResult>('agent_write', args);
        // Also fetch the final metrics if the window missed the done event.
        await replay(id, false).catch(() => undefined);
        return await acceptResult(id, result);
    } catch {
        finish(id, 'failed', '生成请求或草稿恢复失败，请检查连接和本地存储。');
    } finally {
        owned.delete(id);
    }
}

export function subscribeWritingRuns() {
    let disposed = false;
    const syncing = new Set<string>();
    function sync(id: string) {
        if (disposed || syncing.has(id)) return;
        syncing.add(id);
        void replay(id, true).catch(() => {
            if (!owned.has(id)) finish(id, 'interrupted');
        }).finally(() => syncing.delete(id));
    }
    function resume() {
        if (document.hidden) {
            for (const key of Object.keys(useDrafts.getState())) void flushDraft(key);
            return;
        }
        for (const run of Object.values(useAppStore.getState().agentRuns))
            if (run.status === 'running' && !owned.has(run.generationId)) sync(run.generationId);
    }
    const listener = listen<AgentRunEvent>('agent-run-event', ({ payload }) => {
        if (disposed) return;
        const run = current(payload.generation_id);
        if (!run || run.status !== 'running') return;
        if (payload.sequence > run.sequence + 1) sync(payload.generation_id);
        else acceptEvent(payload);
        if (payload.event_type === 'done' && !owned.has(payload.generation_id)) sync(payload.generation_id);
    });
    const unsubscribeDrafts = useDrafts.subscribe((drafts, previous) => {
        for (const [key, entry] of Object.entries(drafts)) {
            const id = entry.draft?.generationId;
            if (id && previous[key] !== entry && entry.status === 'saved' && current(id)?.status === 'unsaved')
                update(id, { status: 'completed', stage: 'completed' });
        }
    });
    const hydrated = useAppStore.persist.onFinishHydration(resume);
    if (useAppStore.persist.hasHydrated()) resume();
    const timer = window.setInterval(resume, 5000);
    document.addEventListener('visibilitychange', resume);
    return () => {
        disposed = true;
        window.clearInterval(timer);
        document.removeEventListener('visibilitychange', resume);
        hydrated();
        unsubscribeDrafts();
        void listener.then(dispose => dispose());
    };
}
