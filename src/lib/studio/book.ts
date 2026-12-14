import { invoke } from '@tauri-apps/api/core';
import { readChapterVersioned } from '../api';
import { chapterFilename, volumeFolder } from '../chapterPaths';
import { makeDraftKey, projectDraftKeys, readDraft } from '../drafts';

export interface Node {
    id: string;
    title: string;
    summary: string;
    status: string;
    level: number;
    key_events: string[];
    characters_involved: string[];
    custom_requirements: string;
    children: Node[];
}
export interface Outline {
    title: string;
    total_target_chapters: number;
    volumes: Node[];
}
interface Snapshot {
    revision: string;
    outline: Outline | null;
    files: Record<string, number>;
    unlinked: number;
}
export interface Chapter {
    node: Node;
    volume: Node;
    index: number;
    number: number;
    state: '定稿' | '草稿' | '已保存' | '待写' | '缺正文';
}
export interface Book {
    revision: string;
    outline: Outline;
    chapters: Chapter[];
    unlinked: number;
}

export function uniqueId() {
    return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) =>
        byte.toString(16).padStart(2, '0'),
    ).join('');
}

export function node(level: number, title: string, summary = ''): Node {
    return {
        id: uniqueId(),
        title,
        summary,
        level,
        status: 'not_started',
        key_events: [],
        characters_involved: [],
        custom_requirements: '',
        children: [],
    };
}

export async function scan(path: string, title: string): Promise<Book> {
    const [snap, drafts] = await Promise.all([
        invoke<Snapshot>('studio_snapshot', { projectPath: path }),
        projectDraftKeys(path),
    ]);
    const outline = snap.outline ?? { title, total_target_chapters: 0, volumes: [] };
    const chapters: Chapter[] = [];
    for (const volume of outline.volumes) {
        const rows = (volume.children ?? []).filter((c) => c.level === 2);
        rows.forEach((c, i) => {
            const done = c.status === 'completed' || c.status === 'revised';
            const size = snap.files[c.id];
            const state = drafts.has(makeDraftKey(path, c.id))
                ? '草稿'
                : size > 0
                  ? done
                      ? '定稿'
                      : '已保存'
                  : done
                    ? '缺正文'
                    : '待写';
            chapters.push({ node: c, volume, index: i + 1, number: chapters.length + 1, state });
        });
    }
    return { revision: snap.revision, outline, chapters, unlinked: snap.unlinked };
}

export function frontier(book: Book) {
    return book.chapters.find((c) => c.state !== '定稿')?.number ?? book.chapters.length + 1;
}

export function progress(book: Book) {
    if (book.unlinked) return '有 ' + book.unlinked + ' 个正文文件未关联章纲，请先核对原稿';
    if (!book.chapters.length) return '尚无章纲，可以从故事想法开始';
    const finished = book.chapters.filter((c) => c.state === '定稿').length;
    const drafts = book.chapters.filter((c) => c.state === '草稿').length;
    const c = book.chapters[frontier(book) - 1];
    return (
        '已定稿 ' +
        finished +
        ' 章 · ' +
        drafts +
        ' 份草稿 · ' +
        (c ? '第 ' + c.number + ' 章' + c.state + (c.node.summary?.trim() ? '' : '，缺章纲') : '已写完现有章纲')
    );
}

export async function manuscript(path: string, ch: Chapter) {
    const key = makeDraftKey(path, ch.node.id);
    const [disk, draft] = await Promise.all([
        readChapterVersioned(path, volumeFolder(ch.volume.title), chapterFilename(ch.node.title)),
        readDraft(key),
    ]);
    if (!disk.success || !disk.revision) throw Error(disk.error || '无法读取正文');
    return {
        key,
        revision: disk.revision,
        draft,
        saved: disk.data ?? '',
        conflict: !!draft && draft.baseRevision !== disk.revision,
        content: draft?.content ?? disk.data ?? '',
    };
}
export type Manuscript = Awaited<ReturnType<typeof manuscript>>;

export function savePlan(path: string, revision: string, outline: Outline) {
    return invoke<string>('studio_save_outline', { projectPath: path, expectedRevision: revision, outline });
}

export type Change = { number: number; before: string; after: string };
export type Plan = { outline: Outline; changes: Change[] };

// The model can supply text only. Ids, order, paths, completed chapters and
// pre-existing settings stay under application control.
export function propose(book: Book, start: number, summaries: string[], replan: boolean): Plan {
    if (book.unlinked) throw Error(progress(book));
    if (start < 1 || start > book.chapters.length + 1 || !summaries.length || summaries.length > 10)
        throw Error('规划范围无效');
    const outline = structuredClone(book.outline);
    if (!outline.volumes.length) outline.volumes.push(node(1, '第一卷'));
    const last = outline.volumes[outline.volumes.length - 1];
    const rows = new Map(outline.volumes.flatMap((v) => (v.children ?? []).map((c) => [c.id, c] as const)));
    const changes: Change[] = [];
    summaries.forEach((after, i) => {
        const number = start + i;
        const current = book.chapters[number - 1];
        if (!after.trim()) throw Error('模型返回了空章纲');
        if (current && (current.state === '定稿' || current.state === '缺正文')) return;
        const target = current ? rows.get(current.node.id)! : node(2, '第' + number + '章');
        if (!current) (last.children ??= []).push(target);
        if ((!replan && target.summary?.trim()) || target.summary === after) return;
        changes.push({ number, before: target.summary ?? '', after });
        target.summary = after;
        // The creation wizard marks placeholder rows as outline gaps.
        if (target.custom_requirements?.startsWith('outline_gap：true')) {
            target.custom_requirements = target.custom_requirements
                .split('\n')
                .filter((line) => !line.startsWith('outline_gap：') && !line.startsWith('补全目标：'))
                .join('\n');
        }
        if (replan) target.key_events = [];
    });
    outline.total_target_chapters = Math.max(
        outline.total_target_chapters || 0,
        book.chapters.length,
        start + summaries.length - 1,
    );
    return { outline, changes };
}
