import type { StateDeltaReport } from '../api';
import type { Change, Outline } from './book';
import type { Decision, Message, Mode, Rule, Turn } from './model';

export type Pending =
    | { kind: 'link'; revision: string; count: number }
    | { kind: 'create'; theme: Awaited<ReturnType<Turn['theme']>>; decision: Decision }
    | { kind: 'plan'; revision: string; changes: Change[]; outline: Outline; decision: Decision }
    | { kind: 'memory'; report: StateDeltaReport; id: string; revision: string }
    | { kind: 'confirm'; decision: Decision; revision?: string; draft?: string; outline?: string };

export interface Session {
    messages: Message[];
    rules: Rule[];
    mode: Mode;
    budget: number;
    limit: number;
    selected?: string;
    pending?: Pending;
    undo?: { before: Outline; expected: string; rules: Rule[] };
    previousDraft?: { chapterId: string; generatedId: string; text: string; revision: string };
    resume?: Decision;
    resumeId?: string;
    running?: string;
    lastCost?: string;
}

export const emptySession = (): Session => ({ messages: [], rules: [], mode: '协作', budget: 180000, limit: 3 });
let database: Promise<IDBDatabase> | undefined;
function open() {
    return (database ??= new Promise<IDBDatabase>((resolve, reject) => {
        const request = indexedDB.open('zhimeng-studio', 1);
        request.onupgradeneeded = () => request.result.createObjectStore('sessions');
        request.onsuccess = () => resolve(request.result);
        request.onerror = () => reject(request.error);
    }).catch((e) => {
        database = undefined;
        throw e;
    }));
}

export async function loadSession(path: string): Promise<Session> {
    const db = await open();
    return new Promise((resolve, reject) => {
        const read = db.transaction('sessions').objectStore('sessions').get(path);
        read.onsuccess = () => resolve(read.result ?? emptySession());
        read.onerror = () => reject(read.error);
    });
}

// Transfer the pre-book conversation only after project creation succeeds.
export async function storeSession(path: string, session: Session, transfer = false) {
    const db = await open();
    await new Promise<void>((resolve, reject) => {
        const tx = db.transaction('sessions', 'readwrite');
        tx.objectStore('sessions').put(session, path);
        if (transfer && path) tx.objectStore('sessions').delete('');
        tx.oncomplete = () => resolve();
        tx.onabort = () => reject(tx.error);
    });
}
