import { createStore } from 'zustand/vanilla';
import { invoke } from '@tauri-apps/api/core';
import { useAppStore } from '../../store';
import {
    aiReviewWriteQuality,
    applyStateDelta,
    checkStateDeltaSync,
    checkWriteQuality,
    createAiProjectInDefaultDir,
    previewStateDelta,
    saveChapterVersioned,
} from '../api';
import { chapterFilename, volumeFolder } from '../chapterPaths';
import { clearDraft, flushDraft, queueDraft, useDrafts } from '../drafts';
import {
    frontier,
    manuscript,
    progress,
    propose,
    savePlan,
    scan,
    type Book,
    type Chapter,
    type Manuscript,
} from './book';
import { connection, Turn, type Decision, type Rule } from './model';
import { emptySession, loadSession, storeSession, type Pending, type Session } from './session';

type View = {
    session: Session;
    book?: Book;
    page?: { ch: Chapter; doc: Manuscript };
    ready: boolean;
    stage: string;
    error: string;
    storageError: boolean;
    input: string;
    memoryStatus?: string;
    reading?: string;
};
const sessions = new Map<string, Studio>();
export function studioFor(path: string) {
    let studio = sessions.get(path);
    if (!studio) {
        studio = new Studio(path);
        sessions.set(path, studio);
    }
    return studio;
}
function current(book: Book, id?: string) {
    return (
        book.chapters.find((c) => c.node.id === id) ??
        book.chapters[frontier(book) - 1] ??
        book.chapters[book.chapters.length - 1]
    );
}
const same = (a: Manuscript, b: Manuscript) => a.revision === b.revision && a.draft?.id === b.draft?.id;
const explain = (e: unknown) => (e instanceof Error ? e.message : String(e));
const pause = /^(先)?(暂停|停下|别写了|等等|停止写作|停一下|停止|暂停写作)[！。!]*$/;
const accept =
    /^(就这么改|就这样|采用|同意|确认|确认定稿|确认创建|好|好的|可以|开始吧|按这个来|确认写入|执行)[。，,！! ]*(接着写|继续写|继续|开始写)?[。！!]*$/;
const reject = /^(保留原版|取消|算了|不要了|放弃|先不改|取消方案|放弃方案)[。！!]*$/;
const undo = /^(撤销改线|撤销调整|撤销大纲|撤销上次改线|撤销)[。！!]*$/;
const resume = /^(继续任务|恢复任务|继续上次任务|接着完成|继续)[。！!]*$/;

export class Studio {
    readonly store = createStore<View>(() => ({
        session: emptySession(),
        ready: false,
        stage: '',
        error: '',
        input: '',
        storageError: false,
    }));
    private turn?: Turn;
    private work = Promise.resolve();
    private saving = Promise.resolve();
    private epoch = 0;
    reportAction(id: string, action: string) {
        if (this.turn?.request !== id || this.turn.cancelled) return;
        this.set({ stage: action.slice(0, 100) });
    }
    private reads = 0;
    private started = false;
    private get view() {
        return this.store.getState();
    }
    private get s() {
        return this.view.session;
    }
    private set = this.store.setState;
    constructor(public path: string) {}

    update(patch: Partial<Session>, transfer = false) {
        const session = { ...this.s, ...patch };
        this.set({ session });
        const path = this.path;
        this.saving = this.saving
            .then(() => storeSession(path, session, transfer))
            .then(() => {
                if (this.view.storageError) this.set({ storageError: false });
            })
            .catch(() => this.set({ storageError: true }));
    }
    private say(content: string, role: 'assistant' | 'user' = 'assistant') {
        this.update({ messages: [...this.s.messages, { role, content }].slice(-200) });
    }
    async open() {
        if (this.started) {
            if (this.view.ready && !this.turn) await this.refresh();
            return;
        }
        this.started = true;
        try {
            const session = await loadSession(this.path);
            this.set({ session });
            if (session.running) {
                this.update({ running: undefined });
                this.say('上次在「' + session.running + '」时中断，已保留完成的步骤。请核对草稿后继续。');
            }
            await this.refresh();
            this.set({ ready: true });
        } catch (e) {
            this.started = false;
            this.set({ error: '对话加载失败，请重试。' + explain(e) });
        }
    }
    private readBook() {
        return scan(this.path, useAppStore.getState().bookTitle || '未命名小说');
    }
    // Local read requests never consume model tokens or cancel a running chapter.
    // Keep quotations out of the persisted transcript and subsequent prompts.
    private async readInChat(text: string, number?: number, kind?: string) {
        this.say(text, 'user');
        try {
            const book = await this.readBook();
            const ch = number === undefined ? current(book, this.s.selected) : book.chapters[number - 1];
            if (kind === '进度') {
                this.say(progress(book) + (ch ? '。当前查看第 ' + ch.number + ' 章。' : ''));
            } else if (kind === '设定') {
                this.set({ reading: this.s.rules.map((r) => r.text).join('\n\n') || '暂时没有记录作者要求。' });
                this.say('以下是这本书的创作要求。');
            } else if (!ch) {
                this.say(number === undefined ? '还没有章节，可以先让我补纲。' : '没有找到第 ' + number + ' 章。');
            } else {
                const outline = kind === '章纲' || kind === '大纲';
                const doc = await manuscript(this.path, ch);
                this.set({
                    reading: outline
                        ? book.chapters
                              .slice(ch.number - 1, ch.number + 4)
                              .map((c) => c.node.title + '　' + (c.node.summary || '未补纲'))
                              .join('\n\n')
                        : doc.content || '这一章还没有正文。',
                });
                if (!this.view.stage && number !== undefined) await this.refresh(ch.node.id);
                this.say(
                    outline
                        ? '从第 ' + ch.number + ' 章开始的近期章纲。'
                        : ch.volume.title + ' · ' + ch.node.title + '（' + ch.state + '）',
                );
            }
        } catch (e) {
            this.say('读取失败。' + explain(e));
        }
        await this.saving;
    }
    async refresh(id?: string) {
        if (!this.path) return;
        const serial = ++this.reads;
        try {
            const book = await this.readBook();
            const ch = current(book, id ?? this.s.selected);
            const doc = ch && (await manuscript(this.path, ch));
            if (serial !== this.reads) return;
            this.set({ book, page: ch && doc ? { ch, doc } : undefined, memoryStatus: undefined, error: '' });
            if (id && ch) this.update({ selected: ch.node.id });
            if (ch && doc?.saved) {
                const sync = await checkStateDeltaSync(this.path, ch.volume.title, ch.node.title, doc.saved);
                if (serial === this.reads && sync) this.set({ memoryStatus: sync.status });
            }
        } catch (e) {
            if (serial === this.reads) this.set({ error: explain(e), book: undefined, page: undefined });
        }
    }
    // Each interruption invalidates in-flight generations immediately. File writes
    // already dispatched finish first. The next turn always rescans their results.
    send(input: string, forced?: Decision['action']) {
        const text = input.trim();
        if (!text || !this.view.ready) return;
        this.set({ reading: undefined });
        const read =
            /^(?:帮我|给我)?(?:看看|查看|读一下|打开|切换到|切到|显示)(?:第\s*(\d+)\s*章)?(?:的)?(正文|草稿|章纲|大纲|设定|进度)?[。？?]*$/.exec(
                text,
            );
        if (this.path && read && (read[1] || read[2]))
            return this.readInChat(text, read[1] ? Number(read[1]) : undefined, read[2]);
        this.turn?.cancel();
        const epoch = ++this.epoch;
        this.say(text, 'user');
        this.set({ error: '', stage: pause.test(text) ? '正在暂停' : '正在接收要求' });
        this.work = this.work.then(async () => {
            if (epoch !== this.epoch) return;
            const turn = new Turn(this.path, this.s.budget, (stage) => {
                this.set({ stage });
                this.update({ running: stage });
            });
            this.turn = turn;
            let error = '';
            try {
                if (pause.test(text)) {
                    this.say('已暂停。已完成的章节和手稿都保留着。');
                    return;
                }
                await this.process(turn, text, forced);
            } catch (e) {
                if (!turn.cancelled) error = explain(e);
            } finally {
                if (this.path) await this.refresh();
                const lastCost = turn.spent
                    ? (turn.estimated ? '约 ' : '') + turn.spent.toLocaleString() + ' Token'
                    : this.s.lastCost;
                this.update({ running: undefined, lastCost });
                this.turn = undefined;
                if (epoch === this.epoch) {
                    this.set({ stage: '', error: error || this.view.error });
                    if (error) this.say('这一步未完成。' + error);
                }
                await this.saving;
            }
        });
        return this.work;
    }

    private async process(turn: Turn, text: string, forced?: Decision['action']) {
        const pending = this.s.pending;
        const book = this.path ? await this.readBook() : undefined;
        turn.check();
        if (pending && reject.test(text)) {
            this.update({ pending: undefined, resume: undefined });
            this.say('已放弃待确认方案，保留当前版本。');
            return;
        }
        if (pending && accept.test(text)) {
            await this.apply(turn, pending, book, /继续写|接着写|开始写/.test(text));
            return;
        }
        if (book && /^(撤销续写|撤销重写|恢复上一稿|恢复上版草稿)[。！!]*$/.test(text)) {
            const previous = this.s.previousDraft;
            const ch = book.chapters.find((c) => c.node.id === previous?.chapterId);
            if (!previous || !ch) throw Error('没有可以恢复的草稿。');
            const doc = await manuscript(this.path, ch);
            turn.check();
            if (doc.draft?.id !== previous.generatedId || doc.revision !== previous.revision)
                throw Error('草稿或正文已变化，未覆盖修改。');
            queueDraft(doc.key, previous.text, doc.revision);
            await flushDraft(doc.key);
            if (useDrafts.getState()[doc.key]?.status !== 'saved') throw Error('恢复的草稿未能保存。');
            this.update({ previousDraft: undefined, selected: ch.node.id, resume: undefined });
            this.say('已恢复第 ' + ch.number + ' 章生成前的手稿。');
            return;
        }
        if (book?.unlinked && /^(关联原稿|恢复目录|重建目录|补齐大纲|继续写|接着写)[。！!]*$/.test(text)) {
            this.link(book);
            return;
        }
        if (undo.test(text)) {
            if (pending) {
                this.update({ pending: undefined });
                this.say('已取消待确认方案。');
                return;
            }
            const undoPlan = this.s.undo;
            if (!book || !undoPlan) {
                this.say('当前没有可撤销的大纲调整。');
                return;
            }
            await savePlan(this.path, undoPlan.expected, undoPlan.before);
            this.update({ undo: undefined, rules: undoPlan.rules, resume: undefined });
            this.say('已恢复上版章纲和创作要求。现有草稿保留，请核对是否还适用。');
            return;
        }
        if (book && this.s.resume && resume.test(text) && !pending) {
            if (this.s.resumeId && book.chapters[this.s.resume.chapter - 1]?.node.id !== this.s.resumeId)
                throw Error('章节顺序已变化，请重新指定写作范围。');
            await this.execute(turn, this.s.resume, book);
            return;
        }
        const selected = book && current(book, this.s.selected);
        const local =
            forced ?? (/^(查看进度|现在写到哪了|写到哪了|进度)[？?]*$/.test(text) ? 'progress' : undefined);
        const decision: Decision = local
            ? { action: local, reply: '', instruction: text, chapter: 0, count: 1, scope: 'chapter', write: false }
            : await turn.decide(
                  text,
                  this.s.messages.slice(0, -1),
                  this.s.rules,
                  book,
                  selected,
                  pending && ('decision' in pending ? pending.decision.instruction : '有待确认的更改'),
              );
        turn.check();
        if (decision.action === 'chat') {
            this.say(decision.reply || '你希望这个想法从哪一章开始影响剧情？');
            return;
        }
        if (decision.action === 'progress') {
            this.say(
                book
                    ? progress(book) + '。' + (selected ? '当前查看第 ' + selected.number + ' 章。' : '')
                    : '还没建书。告诉我你想写的故事就能开始。',
            );
            return;
        }
        if (!book && decision.action !== 'create') {
            this.say('现在还没有打开小说。可以直接说“按这个想法建书并写开篇”，也可以从项目页打开旧书。');
            return;
        }
        if (book && decision.action === 'create') {
            this.say('当前正在创作《' + book.outline.title + '》。请先从项目管理关闭本书，再另开新书。');
            return;
        }
        if (pending && pending.kind === 'plan' && decision.action === 'write') {
            this.say('还有一份未采用的改线方案。可以说“采用，接着写”或“保留原版”。');
            return;
        }
        if (pending && 'decision' in pending && pending.decision.action === decision.action) {
            decision.instruction = (pending.decision.instruction + '\n最新调整：' + decision.instruction).slice(
                -4800,
            );
        }
        if (
            pending &&
            decision.action !== 'plan' &&
            decision.action !== 'create' &&
            decision.action !== 'review'
        ) {
            this.say('有一份待确认的方案。请先采用或放弃，也可以继续讨论。');
            return;
        }
        if (decision.action !== 'review') this.update({ pending: undefined, resume: undefined });
        if (decision.action === 'create') {
            const theme = await turn.theme(decision.instruction);
            turn.check();
            const proposal: Pending = { kind: 'create', theme, decision };
            if (this.s.mode === '辅助') {
                this.update({ pending: proposal });
                this.say('我拟好了《' + theme.title + '》的设定和开篇。可以修改，也可以确认建书。');
            } else await this.apply(turn, proposal);
            return;
        }
        if (book) await this.execute(turn, decision, book);
    }

    private link(book: Book) {
        this.update({ pending: { kind: 'link', revision: book.revision, count: book.unlinked } });
        this.say('检测到原稿但缺少目录。可以从卷目录和文件名恢复章序，全部标为未定稿。原文不会改动。');
    }

    private async apply(turn: Turn, p: Pending, book?: Book, write = false) {
        turn.check();
        if (p.kind === 'create') {
            if (this.path) throw Error('已有打开的项目。');
            const project = await createAiProjectInDefaultDir(p.theme.title, JSON.stringify(p.theme));
            if (!project) throw Error('项目创建失败');
            sessions.delete('');
            this.path = turn.path = project.path;
            sessions.set(project.path, this);
            this.update(
                { pending: undefined, rules: [{ scope: 'book', id: '', text: p.decision.instruction }] },
                true,
            );
            const app = useAppStore.getState();
            app.addRecentProject(project.path);
            if (!app.projectPath) {
                app.setBookTitle(p.theme.title);
                app.setProjectPath(project.path);
            }
            this.say('已在默认项目库创建《' + p.theme.title + '》。' + p.theme.synopsis);
            turn.check();
            if (write || p.decision.write)
                await this.execute(turn, { ...p.decision, action: 'write', chapter: 1 }, await this.readBook());
            return;
        }
        if (!book) throw Error('请先打开作品。');
        if (p.kind === 'link') {
            if (p.count !== book.unlinked) throw Error('原稿数量已变化，请重新检查。');
            const count = await invoke<number>('studio_link_manuscripts', {
                projectPath: this.path,
                title: book.outline.title,
                expectedRevision: p.revision,
            });
            this.update({ pending: undefined });
            const found = await this.readBook();
            this.update({ selected: found.chapters[found.chapters.length - 1]?.node.id });
            this.say('已关联 ' + count + ' 章。请核对目录，默认从最后一份原稿继续。');
            return;
        }
        if (p.kind === 'plan') {
            if (book.revision !== p.revision) throw Error('大纲有变化，请重新规划。');
            const expected = await savePlan(this.path, p.revision, p.outline);
            const updated = await this.readBook();
            const chapter = updated.chapters[p.decision.chapter - 1];
            const rules = this.s.rules.slice();
            if (chapter) rules.push(this.rule(p.decision, chapter));
            const before = structuredClone(p.outline);
            const old = new Map(book.chapters.map((c) => [c.node.id, c.node]));
            for (const volume of before.volumes)
                for (const node of volume.children ?? []) {
                    const original = old.get(node.id);
                    if (original) Object.assign(node, original);
                    else node.summary = '';
                }
            this.update({ pending: undefined, rules, undo: { before, expected, rules: this.s.rules } });
            this.say('已调整 ' + p.changes.length + ' 条章纲，原有正文和草稿都保留。');
            turn.check();
            if (write || p.decision.write) await this.execute(turn, { ...p.decision, action: 'write' }, updated);
            return;
        }
        if (p.kind === 'memory') {
            const ch = book.chapters.find((c) => c.node.id === p.id);
            if (!ch || ch.state !== '定稿' || (await manuscript(this.path, ch)).revision !== p.revision)
                throw Error('正文有变化，请重新提取。');
            turn.check();
            const valid = p.report.candidates.flatMap((c, i) => (c.validation_status === 'valid' ? [i] : []));
            const res = await applyStateDelta(this.path, p.report, valid);
            if (!res) throw Error('没有写入记忆。');
            this.update({ pending: undefined });
            this.say('已写入 ' + res.applied_count + ' 条记忆，跳过 ' + res.skipped_count + ' 条。');
            return;
        }
        if (book.revision !== p.outline) throw Error('大纲已变化，请重新确认目标。');
        if (p.revision) {
            const ch = book.chapters[p.decision.chapter - 1];
            const doc = await manuscript(this.path, ch);
            if (p.revision !== doc.revision || p.draft !== doc.draft?.id) throw Error('手稿已改变，请重新发起。');
        }
        turn.check();
        this.update({ pending: undefined });
        await this.execute(turn, p.decision, book, true);
    }

    private rule(d: Decision, ch: Chapter): Rule {
        return { scope: d.scope, id: d.scope === 'volume' ? ch.volume.id : ch.node.id, text: d.instruction };
    }
    private async execute(turn: Turn, d: Decision, book: Book, confirmed = false) {
        turn.check();
        const selected = current(book, this.s.selected);
        const start =
            d.chapter ||
            ((d.action === 'write' || d.action === 'plan') && selected?.state === '定稿'
                ? frontier(book)
                : selected?.number) ||
            1;
        const ch = book.chapters[start - 1];
        if (book.unlinked) {
            this.link(book);
            return;
        }
        if (start > book.chapters.length + 1) throw Error('目标章超出了当前大纲，请先补齐中间章节。');
        if (d.action === 'plan') {
            const summaries = await turn.outline(book, start, d.instruction, this.s.rules, true);
            const plan = propose(book, start, summaries, true);
            turn.check();
            if (!plan.changes.length) {
                this.say('范围内没有可调整的未定稿章节。');
                return;
            }
            this.update({
                pending: { kind: 'plan', ...plan, revision: book.revision, decision: { ...d, chapter: start } },
            });
            this.say(
                '拟调整第 ' + plan.changes.map((c) => c.number).join('、') + ' 章。定稿不变，你可以继续补充要求。',
            );
            return;
        }
        const doc = ch && (await manuscript(this.path, ch));
        turn.check();
        if (doc?.conflict) throw Error('手稿基于旧版本，请先在写作页比较磁盘版本。');
        if (
            !confirmed &&
            (d.action === 'finalize' ||
                d.action === 'rewrite' ||
                (this.s.mode === '辅助' && ['write', 'remember'].includes(d.action)) ||
                (d.action === 'write' && d.count > 1 && this.s.mode !== '自主'))
        ) {
            this.update({
                pending: {
                    kind: 'confirm',
                    decision: { ...d, chapter: start },
                    revision: doc?.revision,
                    draft: doc?.draft?.id,
                    outline: book.revision,
                },
            });
            const verb =
                d.action === 'finalize'
                    ? '将草稿写入正文并标为定稿'
                    : d.action === 'rewrite'
                      ? '重写为新草稿'
                      : d.action === 'remember'
                        ? '记下创作要求'
                        : '自动补纲并写 ' + Math.min(d.count, this.s.limit) + ' 章草稿';
            this.say('第 ' + start + ' 章 · ' + verb + '。请确认，或者告诉我需要调整的地方。');
            return;
        }
        if (d.action === 'write' || d.action === 'rewrite') {
            await this.writeBatch(turn, book, { ...d, chapter: start });
            return;
        }
        if (!ch || !doc) throw Error('还没有这章，请先补纲。');
        if (d.action === 'remember') {
            this.update({ rules: [...this.s.rules, this.rule(d, ch)], undo: undefined });
            this.say(
                '已记下' + { chapter: '本章', volume: '本卷', book: '全书' }[d.scope] + '要求。' + d.instruction,
            );
            return;
        }
        if (!doc.content.trim()) throw Error('这章还没有正文。');
        if (d.action === 'review') {
            this.set({ stage: '检查正文与叙事' });
            const local = await checkWriteQuality(doc.content);
            if (!local) throw Error('未取得质检结果。');
            turn.check();
            const cfg = connection();
            const review = await turn.interruptible(
                aiReviewWriteQuality(
                    this.path,
                    cfg.endpoint,
                    cfg.apiKey,
                    cfg.model,
                    doc.content,
                    local,
                    undefined,
                    cfg.proxyEnabled,
                    cfg.proxyUrl,
                    cfg.llmDebugEnabled,
                    cfg.maxTokens,
                ),
            );
            turn.check();
            this.say(
                '第 ' +
                    start +
                    ' 章 · ' +
                    (review?.summary || '未获得语义审稿结果') +
                    '\n' +
                    [...local.issues.map((i) => i.message), ...(review?.suggested_actions ?? [])]
                        .slice(0, 8)
                        .join('\n'),
            );
            return;
        }
        if (d.action === 'finalize') {
            const quality = await checkWriteQuality(doc.content);
            if (!quality || quality.status === 'blocked') throw Error('正文未通过本地质检，请先审稿。');
            if (!same(doc, await manuscript(this.path, ch))) throw Error('定稿前手稿已变更，请核对。');
            turn.check();
            const res = await saveChapterVersioned(
                this.path,
                volumeFolder(ch.volume.title),
                chapterFilename(ch.node.title),
                doc.content,
                doc.revision,
                ch.node.id,
            );
            if (!res.success || !res.revision) throw Error(res.error || '正文保存失败');
            if (doc.draft) {
                const currentDraft = useDrafts.getState()[doc.key]?.draft;
                if (currentDraft && currentDraft.id !== doc.draft.id) {
                    if (currentDraft.baseRevision === doc.revision)
                        queueDraft(doc.key, currentDraft.content, res.revision);
                    throw Error('确认的版本已保存，保留了之后的手改稿，暂未定稿。');
                }
                clearDraft(doc.key, doc.draft.id);
                await flushDraft(doc.key);
                if (useDrafts.getState()[doc.key]?.status !== 'saved') throw Error('已保存正文，请检查草稿存储。');
            }
            const outline = structuredClone(book.outline);
            const target = outline.volumes.flatMap((v) => v.children ?? []).find((c) => c.id === ch.node.id)!;
            target.status = 'completed';
            try {
                await savePlan(this.path, book.revision, outline);
            } catch {
                throw Error('已保存正文，但大纲已变动或不可写，请核对完稿状态。');
            }
            this.update({ selected: book.chapters[start]?.node.id, undo: undefined, previousDraft: undefined });
            this.say(
                '第 ' +
                    start +
                    ' 章已定稿。' +
                    (quality.status === 'pass' ? '正在提取人物和剧情变化。' : '存在质检提示，暂未同步记忆。'),
            );
            if (quality.status !== 'pass') return;
            doc.revision = res.revision;
        } else if (ch.state !== '定稿') throw Error('请先定稿，再提取长期记忆。');
        turn.check();
        this.set({ stage: '提取人物、关系与伏笔' });
        const cfg = connection();
        const report = await turn.interruptible(
            previewStateDelta(
                this.path,
                doc.content,
                ch.volume.title,
                ch.node.title,
                cfg.endpoint,
                cfg.apiKey,
                cfg.model,
                cfg.proxyEnabled,
                cfg.proxyUrl,
                cfg.llmDebugEnabled,
                cfg.maxTokens,
            ),
        );
        turn.check();
        if (!report?.content_hash || report.chapter_ref !== ch.volume.title + ' - ' + ch.node.title)
            throw Error('没有取得匹配的记忆报告，可稍后重新提取。');
        if (!report.candidates.some((c) => c.validation_status === 'valid')) {
            this.say('没有通过验证的新增记忆，未写入。');
            return;
        }
        this.update({
            pending: {
                kind: 'memory',
                report: { ...report, raw_model_text: '' },
                id: ch.node.id,
                revision: doc.revision,
            },
        });
        this.say('请核对来源。确认后仅写入通过验证的记忆。');
    }

    private async writeBatch(turn: Turn, initial: Book, d: Decision) {
        let book = initial;
        const count = d.action === 'rewrite' ? 1 : Math.min(this.s.limit, d.count);
        if (count < d.count) this.say('按本次上限，最多生成 ' + count + ' 章。');
        for (let i = 0; i < count; i++) {
            turn.check();
            const number = d.chapter + i;
            this.update({
                resume: { ...d, chapter: number, count: count - i },
                resumeId: book.chapters[number - 1]?.node.id,
            });
            if (number > book.chapters.length + 1) throw Error('大纲缺少中间章节。');
            let ch = book.chapters[number - 1];
            if (ch?.state === '缺正文') throw Error('定稿文件缺失，请核对后再继续。');
            if (ch?.state === '定稿' && d.action !== 'rewrite') {
                this.update({ resume: undefined });
                this.say('第 ' + number + ' 章已定稿，已停止。可以选择待写章节或明确要求重写。');
                return;
            }
            if (!ch?.node.summary?.trim()) {
                const summaries = await turn.outline(book, number, d.instruction, this.s.rules, false);
                const plan = propose(book, number, summaries, false);
                turn.check();
                const next = await savePlan(this.path, book.revision, plan.outline);
                this.say('已补充 ' + plan.changes.length + ' 条近期章纲。');
                book = await this.readBook();
                if (next !== book.revision) throw Error('大纲已改变，请重新检查。');
                ch = book.chapters[number - 1];
            }
            if (!ch) throw Error('未找到目标章节。');
            const doc = await manuscript(this.path, ch);
            if (doc.conflict || (i > 0 && doc.content.trim()))
                throw Error('第 ' + number + ' 章已有手稿或版本冲突，请先核对。');
            turn.check();
            this.update({ selected: ch.node.id, resumeId: ch.node.id });
            this.set({ book, page: { ch, doc }, memoryStatus: undefined });
            const { text, metrics } = await turn.write(
                book,
                ch,
                d.scope === 'chapter' && i > 0 ? '按本章章纲推进' : d.instruction,
                this.s.rules,
                doc.content,
                d.action === 'rewrite',
            );
            const check = await this.readBook();
            const latest = await manuscript(this.path, ch);
            turn.check();
            if (check.revision !== book.revision || !same(doc, latest))
                throw Error('生成期间手稿或大纲已修改，已保留新版本。');
            const draft = queueDraft(doc.key, text, doc.revision);
            await flushDraft(doc.key);
            const entry = useDrafts.getState()[doc.key];
            if (entry?.status !== 'saved' || entry.draft?.id !== draft.id)
                throw Error('草稿未能安全保存，已停止连续写作。');
            this.update({
                previousDraft: doc.content
                    ? { chapterId: ch.node.id, generatedId: draft.id, text: doc.content, revision: doc.revision }
                    : this.s.previousDraft,
            });
            const review = metrics?.semantic_review_status;
            const blocked = !!metrics?.blocked_rule_codes?.length || review === 'blocked';
            const outcome = blocked
                ? '审稿有阻断项'
                : review === 'pass'
                  ? '语义审稿通过'
                  : review === 'warning'
                    ? '审稿有提示'
                    : '语义审稿未完成';
            this.say(
                '第 ' + number + ' 章已存为草稿，共 ' + text.replace(/\s/g, '').length + ' 字。' + outcome + '。',
            );
            this.update({
                resume: i + 1 < count ? { ...d, chapter: number + 1, count: count - i - 1 } : undefined,
                resumeId: book.chapters[number]?.node.id,
            });
            turn.check();
            if (blocked || !review) break;
            book = await this.readBook();
            if (book.revision !== check.revision) throw Error('大纲发生变化，已停止连续写作。');
        }
    }
}
