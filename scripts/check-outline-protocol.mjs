import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

const source = readFileSync(new URL('../src/lib/outlineProtocol.ts', import.meta.url), 'utf8');
const { outputText } = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ESNext },
});
const {
    parseChapterSummaryUpdates, parseChapterTitleUpdates, parseJsonArrayStrict,
    correlatedStreamPayload, outlineBatchSize, runOutlineBatches,
} = await import('data:text/javascript;base64,' + Buffer.from(outputText).toString('base64'));

const targets = [
    { chapterId: 'vol-2/ch-1', chapterIndex: 21 },
    { chapterId: 'vol-2/ch-4', chapterIndex: 24 },
];
const original = '他说：“先走，别回头。” [计时] "三、二、一"';
const rows = targets.map(({ chapterId, chapterIndex }) => ({
    chapter_id: chapterId,
    chapter_index: chapterIndex,
    summary: original,
    key_events: ['惊雷，暴雨'],
    characters_involved: ['江月'],
    title: '标题' + chapterIndex,
}));
const reversed = JSON.stringify([rows[1], rows[0]]);
const summaries = parseChapterSummaryUpdates('\uFEFF```json\n' + reversed + '\n```', targets);
assert.equal(summaries[0].summary, original);
assert.deepEqual(summaries[0].key_events, ['惊雷，暴雨']);
assert.deepEqual(summaries.map(row => row.chapter_id), targets.map(target => target.chapterId));
assert.deepEqual(parseChapterTitleUpdates(reversed, targets).map(row => row.title), ['标题21', '标题24']);

for (const invalid of [
    reversed.slice(0, -1), reversed + '[', reversed + '\n' + reversed,
    '```json\n' + reversed + '\n```\n[]', '{"rows":' + reversed, '{}',
]) assert.throws(() => parseJsonArrayStrict(invalid));

for (const parse of [parseChapterSummaryUpdates, parseChapterTitleUpdates]) {
    for (const invalid of [
        [rows[0]], [rows[0], rows[0]], [...rows, rows[1]], [null, rows[1]],
        ...[
            { chapter_id: 'unknown' }, { chapter_id: ' vol-2/ch-1 ' }, { chapter_id: undefined },
            { chapter_index: undefined }, { chapter_index: 24 }, { chapter_index: '21' },
        ].map(invalid => [{ ...rows[0], ...invalid }, rows[1]]),
    ]) assert.throws(() => parse(JSON.stringify(invalid), targets));
    assert.throws(() => parse(reversed, [targets[0], targets[0]]));
}
for (const malformed of [{ summary: ' ' }, { key_events: ['ok', 3] }, { characters_involved: {} }, { forbidden_moves: null }]) {
    assert.throws(() => parseChapterSummaryUpdates(JSON.stringify([{ ...rows[0], ...malformed }, rows[1]]), targets));
}
assert.throws(() => parseChapterTitleUpdates(JSON.stringify([{ ...rows[0], title: '' }, rows[1]]), targets));
assert.equal(correlatedStreamPayload({ request_id: 'A', payload: '章' }, 'A'), '章');
for (const unrelated of ['章', null, { request_id: 'B', payload: '章' }, { request_id: 'A', payload: 1 }]) {
    assert.equal(correlatedStreamPayload(unrelated, 'A'), null);
}

assert.equal(outlineBatchSize('summary', 128, false), 1);
assert.equal(outlineBatchSize('summary', 4096, false), 8);
assert.equal(outlineBatchSize('summary', 4096, true), 4);
assert.equal(outlineBatchSize('title', 32000, false), 20);
const scope = Array.from({ length: 5 }, (_, i) => ({ chapterId: 'id-' + i, chapterIndex: i + 1 }));
const saved = [];
const progress = [];
const failure = await runOutlineBatches(scope, 2, async batch => async () => {
    if (batch[0].chapterIndex === 3) throw new Error('写入冲突');
    saved.push(...batch);
}, state => progress.push(state.current), () => true, 'summary');
assert.deepEqual(progress, [2]);
assert.equal(failure.error, '写入冲突');
assert.deepEqual(failure.failed, scope.slice(2, 4));
assert.deepEqual(failure.pending, scope.slice(4));
assert.deepEqual(saved, scope.slice(0, 2));
const resumed = await runOutlineBatches([...failure.failed, ...failure.pending], 1,
    async batch => async () => { saved.push(...batch); }, () => {}, () => true, 'summary');
assert.equal(resumed.current, 3);
assert.deepEqual(saved, scope);
let active = true;
const stopped = await runOutlineBatches(scope, 2, async () => async () => { active = false; },
    () => assert.fail('过期任务不能回写进度'), () => active, 'title');
assert.equal(stopped.current, 2);
assert.deepEqual(stopped.pending, scope.slice(2));
// Introduce deterministic response reordering and check the concurrency ceiling.
for (const kind of ['title', 'summary']) {
    const committed = [];
    let activeCount = 0, peak = 0;
    let unblock;
    const first = new Promise(resolve => { unblock = resolve; });
    const running = runOutlineBatches(scope, 1, async ([target]) => {
        if (kind === 'summary') assert.equal(committed.length, target.chapterIndex - 1);
        activeCount++;
        peak = Math.max(activeCount, peak);
        if (target.chapterIndex === 1) await first;
        activeCount--;
        return async () => { committed.push(target); };
    }, () => {}, () => true, kind);
    assert.equal(peak, kind === 'title' ? 2 : 1);
    assert.deepEqual(committed, []);
    unblock();
    assert.equal((await running).current, scope.length);
    assert.deepEqual(committed, scope);
}
const failed = await runOutlineBatches(scope, 1, async ([target]) => {
    if (target.chapterIndex === 1) throw new Error('第一批失败');
    return async () => assert.fail('不得提交预取结果');
}, () => {}, () => true, 'title');
assert.equal(failed.current, 0);
assert.deepEqual(failed.pending, scope.slice(1));
let valid = true;
const cancelled = await runOutlineBatches(scope, 1, async () => {
    await Promise.resolve();
    valid = false;
    return async () => assert.fail('取消后仍提交');
}, () => {}, () => valid, 'title');
assert.equal(cancelled.current, 0);
assert.deepEqual(cancelled.pending, scope);
console.log('大纲协议通过。已验证严格解析、ID 匹配、串流隔离、章纲串行、标题双路预取与顺序提交、断点重试和取消。');
