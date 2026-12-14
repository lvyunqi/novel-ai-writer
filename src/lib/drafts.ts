import { create } from 'zustand';

// Keep the manuscript out of settings.json. One transaction updates one chapter.
// IndexedDB serializes read/write transactions, including across WebViews.
export interface Draft {
    key: string;
    id: string;
    content: string;
    baseRevision: string;
    generationId?: string;
    updatedAt: number;
}
type DraftState = { draft?: Draft; status: 'pending' | 'saving' | 'saved' | 'error' };
export const useDrafts = create<Record<string, DraftState>>(() => ({}));
export const makeDraftKey = (project: string, chapter: string) => JSON.stringify([project, chapter]);

let database: Promise<IDBDatabase> | undefined;
function openDrafts() {
    if (!database) {
        database = new Promise<IDBDatabase>((resolve, reject) => {
            const request = indexedDB.open('zhimeng-writing', 1);
            request.onupgradeneeded = () => request.result.createObjectStore('drafts');
            request.onsuccess = () => resolve(request.result);
            request.onerror = () => reject(request.error);
        }).catch(error => {
            database = undefined;
            throw error;
        });
    }
    return database;
}

const timers = new Map<string, ReturnType<typeof setTimeout>>();
const queues = new Map<string, Promise<void>>();
const persisted = new Map<string, string | undefined>();

// Only enumerate keys on open, even for books with hundreds of pending drafts.
export async function projectDraftKeys(project: string) {
    const db = await openDrafts();
    const prefix = JSON.stringify([project]).slice(0, -1) + ',';
    const keys = await new Promise<IDBValidKey[]>((resolve, reject) => {
        const request = db.transaction('drafts').objectStore('drafts')
            .getAllKeys(IDBKeyRange.bound(prefix, prefix + '\uffff'));
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    });
    const result = new Set(keys.map(String));
    for (const [key, entry] of Object.entries(useDrafts.getState())) {
        if (key.startsWith(prefix)) {
            if (entry.draft) result.add(key);
            else result.delete(key);
        }
    }
    return result;
}

export async function readDraft(key: string): Promise<Draft | undefined> {
    const cached = useDrafts.getState()[key];
    if (cached) return cached.draft;
    const db = await openDrafts();
    const draft = await new Promise<Draft | undefined>((resolve, reject) => {
        const request = db.transaction('drafts').objectStore('drafts').get(key);
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    });
    if (!useDrafts.getState()[key]) {
        persisted.set(key, draft?.id);
        useDrafts.setState({ [key]: { draft, status: 'saved' } });
    }
    return useDrafts.getState()[key].draft;
}

export function flushDraft(key: string) {
    clearTimeout(timers.get(key));
    timers.delete(key);
    const entry = useDrafts.getState()[key];
    if (!entry || entry.status === 'saved' || entry.status === 'saving') return queues.get(key) ?? Promise.resolve();
    const saving: DraftState = { ...entry, status: 'saving' };
    useDrafts.setState({ [key]: saving });
    const commit = (queues.get(key) ?? Promise.resolve()).then(async () => {
        const db = await openDrafts();
        await new Promise<void>((resolve, reject) => {
            const tx = db.transaction('drafts', 'readwrite');
            const store = tx.objectStore('drafts');
            const request = store.get(key);
            request.onsuccess = () => {
                if (request.result?.id !== persisted.get(key)) {
                    tx.abort();
                    return;
                }
                if (entry.draft) store.put(entry.draft, key);
                else store.delete(key);
            };
            tx.oncomplete = () => resolve();
            tx.onabort = () => reject(tx.error);
        });
        persisted.set(key, entry.draft?.id);
        if (useDrafts.getState()[key] === saving)
            useDrafts.setState({ [key]: { ...entry, status: 'saved' } });
    }).catch(() => {
        if (useDrafts.getState()[key] === saving)
            useDrafts.setState({ [key]: { ...entry, status: 'error' } });
    }).finally(() => {
        if (queues.get(key) === commit) queues.delete(key);
    });
    queues.set(key, commit);
    return commit;
}

export function queueDraft(key: string, content: string, baseRevision: string, generationId?: string) {
    clearTimeout(timers.get(key));
    const draft: Draft = {
        key, content, baseRevision, generationId, updatedAt: Date.now(),
        id: generationId || Date.now().toString(36) + '-' + Math.random().toString(36).slice(2),
    };
    useDrafts.setState({ [key]: { draft, status: 'pending' } });
    if (generationId) void flushDraft(key);
    else timers.set(key, setTimeout(() => void flushDraft(key), 800));
    return draft;
}

export function clearDraft(key: string, expectedId?: string) {
    const current = useDrafts.getState()[key]?.draft;
    if (!current || current.id !== expectedId) return;
    useDrafts.setState({ [key]: { status: 'pending' } });
    void flushDraft(key);
}
