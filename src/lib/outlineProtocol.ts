export interface OutlineGenerationTarget {
    chapterId: string;
    chapterIndex: number;
}

export interface ChapterSummaryUpdate {
    chapter_id: string;
    chapter_index: number;
    summary: string;
    key_events: string[];
    characters_involved: string[];
    scene_function?: string;
    ending_hook?: string;
    continuity_note?: string;
    forbidden_moves?: string[];
}

export interface ChapterTitleUpdate {
    chapter_id: string;
    chapter_index: number;
    title: string;
}

/**
 * Extract one complete JSON array without repairing or rewriting its string
 * values. A truncated response is rejected so a later item cannot be applied
 * to the wrong chapter.
 */
export function parseJsonArrayStrict(raw: string): unknown[] {
    const source = raw.replace(/^\uFEFF/, '').trim();
    const fenced = source.match(/^```(?:json)?\s*([\s\S]*?)\s*```$/i);
    let parsed: unknown;
    try {
        parsed = JSON.parse(fenced ? fenced[1] : source);
    } catch {
        throw new Error('模型返回的 JSON 不完整或包含额外内容');
    }
    if (!Array.isArray(parsed)) throw new Error('模型输出不是 JSON 数组');
    return parsed;
}

function asRecord(value: unknown): Record<string, unknown> {
    if (!value || typeof value !== 'object' || Array.isArray(value)) {
        throw new Error('数组包含非对象项');
    }
    return value as Record<string, unknown>;
}

function requiredString(value: unknown, field: string): string {
    if (typeof value !== 'string' || value.trim().length === 0) {
        throw new Error(`字段 ${field} 必须是非空字符串`);
    }
    return value.trim();
}

function stringArray(value: unknown, field: string): string[] {
    if (!Array.isArray(value) || value.some(item => typeof item !== 'string')) {
        throw new Error(`字段 ${field} 必须是字符串数组`);
    }
    return value.map(item => String(item).trim()).filter(Boolean);
}

function validateTargets(items: unknown[], targets: OutlineGenerationTarget[]): Map<string, Record<string, unknown>> {
    if (items.length !== targets.length) {
        throw new Error(`模型返回 ${items.length} 项，目标为 ${targets.length} 项`);
    }
    const expected = new Map(targets.map(target => [target.chapterId, target]));
    if (!expected.size || expected.size !== targets.length || new Set(targets.map(target => target.chapterIndex)).size !== targets.length) {
        throw new Error('目标章节为空或重复');
    }
    const result = new Map<string, Record<string, unknown>>();
    for (const item of items) {
        const record = asRecord(item);
        const chapterId = requiredString(record.chapter_id, 'chapter_id');
        const target = record.chapter_id === chapterId && expected.get(chapterId);
        if (!target) throw new Error(`模型返回未知 chapter_id：${chapterId}`);
        if (result.has(chapterId)) throw new Error(`模型重复返回 chapter_id：${chapterId}`);
        if (!Number.isSafeInteger(target.chapterIndex) || target.chapterIndex < 1 || record.chapter_index !== target.chapterIndex) {
            throw new Error(`chapter_id ${chapterId} 的 chapter_index 不匹配`);
        }
        result.set(chapterId, record);
    }
    return result;
}

export function parseChapterSummaryUpdates(raw: string, targets: OutlineGenerationTarget[]): ChapterSummaryUpdate[] {
    const records = validateTargets(parseJsonArrayStrict(raw), targets);
    return targets.map(target => {
        const record = records.get(target.chapterId)!;
        return {
            chapter_id: target.chapterId,
            chapter_index: target.chapterIndex,
            summary: requiredString(record.summary, 'summary'),
            key_events: stringArray(record.key_events, 'key_events'),
            characters_involved: stringArray(record.characters_involved, 'characters_involved'),
            scene_function: record.scene_function === undefined ? undefined : requiredString(record.scene_function, 'scene_function'),
            ending_hook: record.ending_hook === undefined ? undefined : requiredString(record.ending_hook, 'ending_hook'),
            continuity_note: record.continuity_note === undefined ? undefined : requiredString(record.continuity_note, 'continuity_note'),
            forbidden_moves: record.forbidden_moves === undefined ? undefined : stringArray(record.forbidden_moves, 'forbidden_moves'),
        };
    });
}

export function parseChapterTitleUpdates(raw: string, targets: OutlineGenerationTarget[]): ChapterTitleUpdate[] {
    const records = validateTargets(parseJsonArrayStrict(raw), targets);
    return targets.map(target => {
        const record = records.get(target.chapterId)!;
        return {
            chapter_id: target.chapterId,
            chapter_index: target.chapterIndex,
            title: requiredString(record.title, 'title'),
        };
    });
}

export type OutlineBatchKind = 'summary' | 'title';

export interface OutlineBatchResult {
    current: number;
    total: number;
    failed: OutlineGenerationTarget[];
    pending: OutlineGenerationTarget[];
    error?: string;
}

export function correlatedStreamPayload(event: unknown, requestId: string): string | null {
    if (!event || typeof event !== 'object') return null;
    const value = event as { request_id?: string; payload?: string };
    return value.request_id === requestId && typeof value.payload === 'string' ? value.payload : null;
}

export function outlineBatchSize(kind: OutlineBatchKind, maxTokens: number, retry: boolean): number {
    // Reserve space for JSON punctuation, IDs and all continuity fields.
    const perChapter = kind === 'summary' ? 480 : 90;
    const limit = kind === 'summary' ? 10 : 20;
    const size = Math.min(limit, Math.floor(maxTokens / perChapter));
    return Math.max(1, retry ? Math.floor(size / 2) : size);
}

// Only title requests can overlap. Their commits still run in chapter order.
type Commit = () => Promise<void>;
type Prepared = { commit: Commit } | { error: unknown };
export async function runOutlineBatches(
    targets: OutlineGenerationTarget[],
    size: number,
    prepare: (batch: OutlineGenerationTarget[]) => Promise<Commit>,
    onProgress: (state: OutlineBatchResult) => void,
    isActive: () => boolean,
    kind: OutlineBatchKind,
): Promise<OutlineBatchResult> {
    if (!Number.isSafeInteger(size) || size < 1) throw new Error('批次大小无效');
    const total = targets.length;
    let current = 0;
    // Observe rejection even if an earlier batch fails before this one is consumed.
    const start = async (offset: number): Promise<Prepared> => {
        try {
            return { commit: await prepare(targets.slice(offset, offset + size)) };
        } catch (error) {
            return { error };
        }
    };
    let next: Promise<Prepared> | undefined;
    while (current < total && isActive()) {
        const batch = targets.slice(current, current + size);
        const prepared = next ?? start(current);
        next = kind === 'title' && current + size < total && isActive() ? start(current + size) : undefined;
        try {
            const result = await prepared;
            if (!isActive()) break;
            if ('error' in result) throw result.error;
            await result.commit();
        } catch (error) {
            if (!isActive()) break;
            return {
                current, total, failed: batch, pending: targets.slice(current + batch.length),
                error: error instanceof Error ? error.message : String(error),
            };
        }
        current += batch.length;
        if (isActive()) onProgress({ current, total, failed: [], pending: targets.slice(current) });
    }
    return { current, total, failed: [], pending: targets.slice(current) };
}
