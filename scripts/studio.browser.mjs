import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { createElement } from 'react';
import { createRoot } from 'react-dom/client';
import '../src/index.css';

const check = (ok, label) => {
    if (!ok) throw Error(label);
};
const wait = async (test, label) => {
    for (let i = 0; i < 180; i++) {
        if (test()) return;
        await new Promise((r) => setTimeout(r, 15));
    }
    throw Error(label + ' ' + document.body.innerText.slice(-350));
};
const project = 'studio-test';
const ok = (data) => ({ success: true, data: JSON.stringify(data) });
let outline = null,
    revision = 'missing',
    saved = '',
    cancel = '',
    delayed = false,
    release,
    mismatch = false;
let sent = 0;
const chapters = () => outline.volumes[0].children;
mockWindows('main');
mockIPC((cmd, args) => {
    if (cmd === 'plugin:store|load') return 1;
    if (cmd === 'plugin:store|get') return [undefined, false];
    if (cmd.startsWith('plugin:store|')) return;
    if (cmd === 'chat_stream') {
        const { request } = JSON.parse(args.messages[1].content);
        check(args.requestId && args.includeUsage && !args.emitContent, '规划请求隔离');
        const json = (o) => ok({ content: JSON.stringify(o), total_tokens: 500 });
        const payload = JSON.parse(args.messages[1].content);
        if (payload.chapters)
            return json({
                chapters: payload.chapters.map((c) => ({
                    number: mismatch ? 1 : c.number,
                    summary: '只留下笔迹，沿线索追查。',
                })),
            });
        if (payload.instruction)
            return json({
                title: '雾港来信',
                target_chapters: 8,
                synopsis: '明天寄来的信',
                volumes: [
                    {
                        title: '灯塔',
                        summary: '风暴前夜',
                        chapters: [{ title: '来信', summary: '守塔人收到信。' }],
                    },
                ],
            });
        if (request.includes('建书')) return json({ action: 'create', instruction: '悬疑，灯塔', write: true });
        if (request.includes('连写')) return json({ action: 'write', chapter: 2, count: 2 });
        if (request.includes('如果')) return json({ action: 'plan', reply: '先推演。' });
        if (request.includes('哥哥'))
            return json({ action: 'plan', chapter: 1, scope: 'volume', instruction: '哥哥先别出场' });
        return json({ action: 'chat', reply: '我们可以继续推演。' });
    }
    if (cmd === 'create_ai_project_in_default_dir') {
        const t = JSON.parse(args.themeJson);
        check(!outline, '重复创建');
        const v = t.volumes[0];
        outline = {
            title: t.title,
            total_target_chapters: t.target_chapters,
            volumes: [
                {
                    ...v,
                    level: 1,
                    id: 'vol',
                    children: Array.from({ length: v.chapter_count }, (_, i) => ({
                        title: '第' + (i + 1) + '章',
                        level: 2,
                        id: 'ch' + i,
                        status: 'not_started',
                        summary: v.chapters[i]?.summary || '',
                        key_events: [],
                        characters_involved: [],
                        children: [],
                    })),
                },
            ],
        };
        revision = 'v1';
        return ok({ path: project, name: t.title });
    }
    if (cmd === 'studio_snapshot')
        return structuredClone({ outline, revision, files: saved ? { ch0: saved.length } : {}, unlinked: 0 });
    if (cmd === 'studio_save_outline') {
        check(revision === args.expectedRevision, '大纲冲突');
        outline = structuredClone(args.outline);
        revision += 'x';
        return revision;
    }
    if (cmd === 'list_knowledge_entries') return [];
    if (cmd === 'read_chapter_versioned') {
        const exists = saved && args.filename === '第1章.md';
        return { success: true, revision: exists ? 'disk1' : 'missing', data: exists ? saved : '' };
    }
    if (cmd === 'save_chapter_versioned') {
        saved = args.content;
        return { success: true, revision: 'disk1' };
    }
    if (cmd === 'check_write_quality') return ok({ status: 'pass', issues: [] });
    if (cmd === 'check_state_delta_sync') return ok({ status: 'none' });
    if (cmd === 'preview_state_delta')
        return ok({
            chapter_ref: args.volumeTitle + ' - ' + args.chapterTitle,
            content_hash: 'hash',
            candidates: [
                { validation_status: 'valid', name: '沈禾', summary: '守塔人', evidence: '灯塔' },
                { validation_status: 'blocked' },
            ],
        });
    if (cmd === 'apply_state_delta') {
        check(args.selectedIndices.join(',') === '0', '仅写入有效来源');
        return ok({ applied_count: 1, skipped_count: 0 });
    }
    if (cmd === 'preview_chapter_context')
        return ok({
            current_chapter: { chapter_index: args.chapterIndex, chapter_id: args.chapterId },
            chapter_contract: { required_beats: [] },
            budget: { hash: 'source' },
            context_pack_version: 2,
        });
    if (cmd === 'agent_write') {
        sent++;
        if (delayed)
            return new Promise((resolve) => {
                release = () => resolve({ success: true, data: '<story>迟到的旧稿</story>' });
            });
        if (args.chapterIndex === 3) check(args.userPrompt.includes('上章待定草稿末尾'), '连写未接前稿');
        return {
            success: true,
            data: '<story>灯塔的影子缓缓落在海面，沈禾拆开信封。第' + args.chapterIndex + '次来信。</story>',
        };
    }
    if (cmd === 'cancel_agent_run') {
        cancel = args.generationId;
        release?.();
        return true;
    }
    if (cmd === 'get_agent_run_events')
        return [
            {
                event_type: 'done',
                sequence: 1,
                payload: { metrics: { semantic_review_status: 'pass', total_tokens: 1200 } },
            },
        ];
    throw Error('unexpected ' + cmd);
});
async function run() {
    const [
        { default: StudioPage },
        { studioFor, Studio },
        { useAppStore },
        { readDraft, makeDraftKey, queueDraft },
        { loadSession },
        { Turn },
    ] = await Promise.all([
        import('../src/pages/Studio'),
        import('../src/lib/studio/controller'),
        import('../src/store'),
        import('../src/lib/drafts'),
        import('../src/lib/studio/session'),
        import('../src/lib/studio/model'),
    ]);
    useAppStore.setState({ llmApiKey: 'synthetic' });
    document.getElementById('root').style.height = '100dvh';
    createRoot(document.getElementById('root')).render(createElement(StudioPage));
    const view = () => studio.store.getState();
    const studio = studioFor('');
    const box = () => document.querySelector('[aria-label="和织梦对话"]');
    await wait(() => box() && view().ready, '加载会话');
    if (location.search.includes('blank')) return;
    const limited = new Turn(project, 50, () => {});
    limited.charge(50, 0);
    let stopped = false;
    try {
        limited.begin('写作');
    } catch {
        stopped = true;
    }
    check(stopped, '预算耗尽后仍发起写作');
    const type = (text) => {
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(box(), text);
        box().dispatchEvent(new Event('input', { bubbles: true }));
    };
    type('帮我建书，写一本悬疑小说，守塔人每晚收到一封明天寄来的信。直接开始吧。');
    await wait(() => !document.querySelector('.studio-submit').disabled, '输入被禁用');
    box().dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }));
    check(!view().stage, '中文输入法误送');
    document.querySelector('.studio-submit').click();
    await wait(() => !view().stage && view().page, '未建书');
    check(sent === 1 && view().page.ch.state === '草稿' && !saved, '首章只存草稿');
    check(studioFor(project) === studio && studioFor('') !== studio, '会话未隔离');
    const key = makeDraftKey(project, 'ch0');
    const first = (await readDraft(key)).content;
    const rect = box().getBoundingClientRect();
    check(rect.bottom <= innerHeight && rect.width > 140 && rect.top > 0, '聊天框遮挡');
    await studio.send('如果哥哥其实是反派呢？');
    check(!view().session.pending && chapters()[0].summary === '守塔人收到信。', '讨论改动了剧情');
    delayed = true;
    const old = studio.send('接着写', 'write');
    await wait(() => release, '没有启动写作');
    check(!box().disabled, '插话输入框不可用');
    const newer = studio.send('等一下，哥哥不要出场，只留笔迹。');
    await Promise.all([old, newer]);
    check(cancel && (await readDraft(key)).content === first, '迟到结果覆盖正文');
    check(view().session.pending?.kind === 'plan', '插话没有生成改线方案');
    if (location.search.includes('preview')) return;
    await studio.send('确认');
    check(chapters()[0].summary.includes('笔迹'), '未采用改线');
    await studio.send('撤销改线');
    check(chapters()[0].summary === '守塔人收到信。', '未恢复大纲');
    mismatch = true;
    await studio.send('哥哥先不出场');
    check(view().error && !view().session.pending, '错序章纲不应写入');
    mismatch = false;
    release = undefined;
    const race = studio.send('继续写', 'write');
    await wait(() => release, '没有启动第二次写作');
    queueDraft(key, '手动修改的灯塔', 'missing');
    release();
    await race;
    check((await readDraft(key)).content === '手动修改的灯塔' && view().error, '手稿丢失');
    delayed = false;
    await studio.send('定稿', 'finalize');
    check(!saved && view().session.pending.kind === 'confirm', '未经确认写入定稿');
    await studio.send('确认');
    check(saved === '手动修改的灯塔' && view().session.pending?.kind === 'memory', '保存或记忆预览失败');
    await studio.send('确认写入');
    check(!view().session.pending && view().book.chapters[0].state === '定稿', '记忆未完成');
    studio.update({ mode: '自主' });
    await studio.send('连写两章');
    check(
        view().book.chapters[2].state === '草稿' && view().book.chapters[1].state === '草稿',
        '多章创作失败 ' + view().error,
    );
    check(view().book.chapters[3].node.summary, '未滚动补纲');
    await studio.send('查看第 3 章');
    check(view().reading.includes('第3次来信'), '对话读取原稿失败');
    await studio.send('看看章纲');
    check(view().reading.includes('沿线索追查'), '对话读取章纲失败');
    const last = await loadSession(project);
    check(
        last.messages.length > 6 && last.mode === '自主' && !last.running,
        '会话持久化失败 ' + [last.messages.length, last.mode, last.running, view().storageError].join('/'),
    );
    const reopened = new Studio(project);
    await reopened.open();
    check(
        reopened.store.getState().page.ch.number === 3 &&
            reopened.store.getState().session.messages.length === last.messages.length,
        '重新打开未恢复进度',
    );
    const third = makeDraftKey(project, 'ch2');
    const original = (await readDraft(third)).content;
    const before = sent;
    studio.update({ mode: '辅助' });
    await studio.send('写下一段', 'write');
    check(sent === before && view().session.pending?.kind === 'confirm', '辅助模式缺少确认');
    await studio.send('确认');
    check((await readDraft(third)).content.startsWith(original), '未保留第三章手稿');
    await studio.send('恢复上一稿');
    check((await readDraft(third)).content === original, '未能撤销续写');
    await studio.send('修改章纲', 'plan');
    revision += 'manual';
    await studio.send('确认');
    check(view().error.includes('大纲有变化'), '旧改线方案覆盖新大纲');
    await studio.send('取消');
    check(!view().session.pending, '未清除确认状态');
    const button = (label) =>
        [...document.querySelectorAll('button')].find((b) => b.textContent === label && b.offsetWidth > 0);
    button('正文').click();
    await wait(() => button('手改'), '正文不可编辑');
    button('手改').click();
    await wait(() => document.querySelector('.studio-editor'), '手稿编辑器未显示');
    const edit = document.querySelector('.studio-editor');
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(edit, '手写到一半');
    edit.dispatchEvent(new Event('input', { bubbles: true }));
    type('如果哥哥还活着呢？');
    await wait(() => !document.querySelector('.studio-submit').disabled, '编辑期间禁用对话');
    document.querySelector('.studio-submit').click();
    await wait(() => !view().stage, '手改插话未结束');
    check((await readDraft(third)).content === '手写到一半', '插话清除手改稿');
}
run()
    .then(() => {
        if (!location.search) return fetch('/studio-result', { method: 'POST', body: 'ok' });
    })
    .catch((e) => {
        console.error(e);
        document.body.dataset.failure = String(e);
        if (!location.search) return fetch('/studio-result', { method: 'POST', body: e.message + ' ' + e.stack });
    });
