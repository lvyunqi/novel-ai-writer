import { useEffect, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { BookMark, Elapsed, InkBook, TaskPulse } from '../components/ui/Ink';
import { useStore } from 'zustand';
import { ArrowUp, BookOpen, Check, ChevronDown, Feather, Pause, PencilLine, Settings2, X, Lightbulb, PenLine, CornerDownLeft, ListChecks, CircleCheck, Compass, ArrowUpRight } from 'lucide-react';
import { useAppStore } from '../store';
import { useDrafts, queueDraft, flushDraft } from '../lib/drafts';
import { progress } from '../lib/studio/book';
import { studioFor, type Studio } from '../lib/studio/controller';
import type { Pending } from '../lib/studio/session';
import type { Decision, Mode } from '../lib/studio/model';
import './Studio.css';
import { listen } from '@tauri-apps/api/event';
import type { AgentRunEvent } from '../lib/api';

function LiveTask({ stage }: { stage: string }) {
    const [steps, setSteps] = useState<string[]>([]);
    useEffect(() => {
        setSteps((old) => old[old.length - 1] === stage ? old : [...old.slice(-11), stage]);
    }, [stage]);
    return (
        <details className="live-task">
            <summary>
                <TaskPulse />
                <span key={stage}>{stage}</span>
                <Elapsed />
                <ChevronDown size={15} />
            </summary>
            <ol>
                {steps.slice(0, -1).map((step, i) => (
                    <li key={i}><CircleCheck size={14} />{step}</li>
                ))}
                <li><TaskPulse />{stage}</li>
            </ol>
        </details>
    );
}

function Proposal({ item }: { item: Pending }) {
    return (
        <section className="proposal" aria-label="待确认方案">
            <span className="approval-label"><ListChecks size={16} />请核对方案</span>
            {item.kind === 'create' && (
                <>
                    <h3>《{item.theme.title}》</h3>
                    <p>{item.theme.synopsis}</p>
                    <p>{item.theme.main_characters.map((c) => c.name).join('、')}</p>
                    {item.theme.volumes.map((v) => (
                        <details key={v.title}>
                            <summary>
                                {v.title} · {v.chapter_count} 章
                            </summary>
                            <p>{v.summary}</p>
                            {v.chapters.map((c) => (
                                <p key={c.title}>
                                    {c.title}　{c.summary}
                                </p>
                            ))}
                        </details>
                    ))}
                </>
            )}
            {item.kind === 'link' && <p>按文件名关联 {item.count} 个章节，保留所有原文。</p>}
            {item.kind === 'plan' && (
                <>
                    <h3>章纲调整预览</h3>
                    <p>{item.decision.instruction}</p>
                    {item.changes.map((c) => (
                        <details key={c.number}>
                            <summary>
                                第 {c.number} 章　{c.after.slice(0, 22)}
                                {c.after.length > 22 ? '…' : ''}
                            </summary>
                            {c.before && <del>{c.before}</del>}
                            <p>{c.after}</p>
                        </details>
                    ))}
                    <p className="quiet">采用后将用新章纲替换这些章节的事件清单。可在下次改纲前撤销。</p>
                </>
            )}
            {item.kind === 'confirm' && <p>{item.decision.instruction}</p>}
            {item.kind === 'memory' && (
                <>
                    <h3>{item.report.chapter_ref} · 待写入记忆</h3>
                    {item.report.candidates
                        .filter((c) => c.validation_status === 'valid')
                        .map((c, i) => (
                            <div key={i}>
                                <strong>{c.name}</strong>　{c.summary}
                                <p className="quiet">原文　{c.evidence}</p>
                            </div>
                        ))}
                </>
            )}
        </section>
    );
}

function Preferences({ studio }: { studio: Studio }) {
    const s = useStore(studio.store, (v) => v.session);
    return (
        <section className="studio-settings">
            <label>
                创作方式
                <select value={s.mode} onChange={(e) => studio.update({ mode: e.target.value as Mode })}>
                    <option>辅助</option>
                    <option>协作</option>
                    <option>自主</option>
                </select>
            </label>
            <p className="quiet">
                {s.mode === '辅助'
                    ? '建书、记要求和动笔前先确认。'
                    : s.mode === '协作'
                      ? '允许补纲和单章试写，连写前先确认。'
                      : '按指令连续生成草稿。改线、重写与定稿仍需确认。'}
            </p>
            <label>
                每次最多写
                <select value={s.limit} onChange={(e) => studio.update({ limit: Number(e.target.value) })}>
                    {Array.from({ length: 10 }, (_, i) => (
                        <option key={i} value={i + 1}>
                            {i + 1} 章
                        </option>
                    ))}
                </select>
            </label>
            <label>
                单次 Token 预算
                <select value={s.budget} onChange={(e) => studio.update({ budget: Number(e.target.value) })}>
                    {[20000, 60000, 180000, 500000, 1000000, 3000000].map((n) => (
                        <option key={n} value={n}>
                            {n.toLocaleString()}
                        </option>
                    ))}
                </select>
            </label>
            <p className="quiet">
                在模型步骤之间检查用量，单步可能超出。未返回用量时估算。独立审稿和记忆提取另计。
            </p>
            <button onClick={() => useAppStore.getState().setActivePanel('settings')}>模型与连接设置</button>
        </section>
    );
}

type Pane = '对话' | '正文' | '章纲' | '设定';
export default function StudioPage() {
    const path = useAppStore((s) => s.projectPath) || '';
    const title = useAppStore((s) => s.bookTitle);
    const studio = studioFor(path);
    const v = useStore(studio.store);
    const { session: s, book, page, stage, input } = v;
    const [pane, setPane] = useState<Pane>('对话');
    const [settings, setSettings] = useState(false);
    const [editing, setEditing] = useState(false);
    const [guide, setGuide] = useState(true);
    const inputRef = useRef<HTMLTextAreaElement>(null);
    const list = useRef<HTMLDivElement>(null);
    const local = useDrafts((state) => (page ? state[page.doc.key] : undefined));
    const draft = local?.draft;
    const text = draft?.content ?? page?.doc.saved ?? '';
    const paper = pane === '对话' ? '正文' : pane;
    const pending = s.pending;
    const busy = !!stage;
    const navigate = useAppStore((state) => state.setActivePanel);
    useEffect(() => {
        void studio.open();
        const sync = () => {
            if (!studio.store.getState().stage) void studio.refresh();
        };
        window.addEventListener('focus', sync);
        const listener = listen<AgentRunEvent>('agent-run-event', ({ payload }) => {
            if (payload.event_type === 'action' && typeof payload.payload === 'string')
                studio.reportAction(payload.generation_id, payload.payload);
        }).catch(() => undefined);
        return () => {
            window.removeEventListener('focus', sync);
            void listener.then((stop) => stop?.());
        };
    }, [studio]);
    useEffect(() => {
        if (list.current) {
            const excerpt = list.current.querySelector<HTMLElement>('.chat-reading');
            list.current.scrollTop = excerpt
                ? list.current.scrollTop +
                  excerpt.getBoundingClientRect().top -
                  list.current.getBoundingClientRect().top -
                  56
                : list.current.scrollHeight;
        }
    }, [s.messages, pending, pane, v.reading]);
    useEffect(() => {
        setEditing(false);
    }, [page?.ch.node.id]);
    useEffect(() => {
        const key = page?.doc.key;
        return () => {
            if (key) void flushDraft(key);
        };
    }, [page?.doc.key]);
    function submit(message: string, action?: Decision['action']) {
        if (!v.ready || !message.trim()) return;
        setPane('对话');
        setSettings(false);
        void studio.send(message, action);
    }
    function send() {
        if (!input.trim() || !v.ready) return;
        studio.store.setState({ input: '' });
        submit(input);
        inputRef.current?.focus();
    }
    function suggest(prompt: string) {
        studio.store.setState({ input: input ? input + '\n' + prompt : prompt });
        inputRef.current?.focus();
    }
    const suggestions = busy
        ? ['等一下，先别揭晓真相。', '接下来放慢节奏，多写人物对话。']
        : ['帮我建书，写一本悬疑小说，主角是守塔人，先写第一章。', '先陪我聊聊故事灵感。'];
    const nav = (p: Pane) => (
        <button
            key={p}
            aria-pressed={p === pane}
            onClick={() => {
                setPane(p);
                setSettings(false);
            }}
        >
            {p === pane && <motion.span layoutId="small-pane" className="selected-pane" />}
            {p}
        </button>
    );
    return (
        <div className={'studio' + (path ? ' has-book' : '') + (pane === '对话' ? '' : ' show-paper')}>
            <header className="studio-top">
                <h2>
                    <Feather size={19} />
                    <span>{path ? book?.outline.title || title || '对话创作' : '对话创作'}</span>
                </h2>
                <button onClick={() => setSettings(!settings)} aria-expanded={settings} aria-label="创作设置">
                    <Settings2 size={16} />
                    {s.mode}
                    <ChevronDown size={14} />
                </button>
                <button aria-label="项目管理" onClick={() => navigate('dashboard')}>
                    <BookOpen size={18} />
                    <span className="wide">项目管理</span>
                </button>
            </header>
            {path && (
                <nav className="small-tabs" aria-label="创作视图">
                    {(['对话', '正文', '章纲', '设定'] as const).map(nav)}
                </nav>
            )}
            <div className="studio-work" data-welcome={!path && !s.messages.length && !busy || undefined}>
                <section className="studio-chat" aria-label="创作对话">
                    <div className="studio-log" ref={list}>
                        {book && <p className="quiet">{progress(book)}</p>}
                        {!s.messages.length && (
                            <div className="welcome">
                                <InkBook />
                                <h1>{path ? '今天想从哪里接着写？' : '你想讲一个怎样的故事？'}</h1>
                                <p>
                                    {path
                                        ? '可以直接续写、讨论转折，或者把手稿交给我审一遍。'
                                        : '人物、一段对白、一个没想好结局的念头，都可以。'}
                                </p>
                                {!path && (
                                    <p className="quiet">
                                        说“帮我建书”即可保存到默认项目库。
                                        <button onClick={() => navigate('settings')}>配置模型</button>
                                    </p>
                                )}
                            </div>
                        )}
                        <div role="log" aria-label="聊天记录">
                            {s.messages.map((m, i) =>
                                m.role === 'user' ? (
                                    <p className="studio-user" key={i}>
                                        {m.content}
                                    </p>
                                ) : (
                                    <div key={i} className="studio-reply">
                                        <strong>
                                            <BookMark size={21} />
                                            织梦
                                        </strong>
                                        <p>{m.content}</p>
                                    </div>
                                ),
                            )}
                        </div>
                        {busy && <LiveTask stage={stage} />}
                        {pending && <Proposal item={pending} />}
                        {v.reading && <div className="studio-prose chat-reading">{v.reading}</div>}
                        {!v.ready && v.error && <button onClick={() => void studio.open()}>重新加载</button>}
                        {v.error && !s.messages[s.messages.length - 1]?.content.includes(v.error) && (
                            <p role="alert">{v.error}</p>
                        )}
                        {v.error && (
                            <div className="studio-tools">
                                <button onClick={() => navigate('settings')}>检查模型设置</button>
                                {path && <button onClick={() => void studio.refresh()}>重新读取</button>}
                            </div>
                        )}
                        {s.lastCost && <p className="quiet">上次用量　{s.lastCost}</p>}
                    </div>
                </section>
                {path && (
                    <section className="studio-paper" aria-label="小说工作区">
                        <nav className="studio-tabs" aria-label="作品内容">
                            {(['正文', '章纲', '设定'] as const).map((p) => (
                                <button key={p} aria-pressed={paper === p} onClick={() => setPane(p)}>
                                    {paper === p && <motion.span layoutId="paper-pane" className="selected-pane" />}
                                    {p}
                                </button>
                            ))}
                            <button
                                className="to-editor"
                                onClick={() =>
                                    navigate(
                                        paper === '设定' ? 'knowledge' : paper === '章纲' ? 'outline' : 'write',
                                    )
                                }
                            >
                                专业编辑 <ArrowUpRight size={15} />
                            </button>
                        </nav>
                        <div className="paper-content" key={paper}>
                            {paper === '正文' && page && (
                                <>
                                    <div className="chapter-select">
                                        <select
                                            aria-label="选择章节"
                                            value={page.ch.node.id}
                                            disabled={busy || editing}
                                            onChange={(e) => void studio.refresh(e.target.value)}
                                        >
                                            {book?.chapters.map((c) => (
                                                <option key={c.node.id} value={c.node.id}>
                                                    {c.volume.title} / {c.node.title} · {c.state}
                                                </option>
                                            ))}
                                        </select>
                                        <button
                                            disabled={page.doc.conflict}
                                            onClick={() => {
                                                if (editing)
                                                    void flushDraft(page.doc.key).then(() => studio.refresh());
                                                setEditing(!editing);
                                            }}
                                        >
                                            {editing ? <Check size={16} /> : <PencilLine size={16} />}
                                            {editing ? '完成' : '手改'}
                                        </button>
                                    </div>
                                    <p className="quiet">
                                        {draft
                                            ? local?.status === 'saved'
                                                ? '已存本地草稿'
                                                : '正在保存草稿'
                                            : page.ch.state}
                                        {v.memoryStatus &&
                                            ' · ' +
                                                ({
                                                    synced: '记忆已同步',
                                                    none: '尚未同步记忆',
                                                    stale: '记忆待更新',
                                                }[v.memoryStatus] || '')}
                                    </p>
                                    {page.doc.conflict && (
                                        <p role="alert">磁盘正文已变更，请在专业编辑中比较版本。</p>
                                    )}
                                    <h2>{page.ch.node.title}</h2>
                                    {editing ? (
                                        <textarea
                                            className="studio-editor"
                                            aria-label="编辑本章草稿"
                                            value={text}
                                            onChange={(e) =>
                                                queueDraft(page.doc.key, e.target.value, page.doc.revision)
                                            }
                                        />
                                    ) : (
                                        <div className="studio-prose">
                                            {text ||
                                                page.ch.node.summary ||
                                                '还没有正文。可以让我先补纲，再写这一章。'}
                                        </div>
                                    )}
                                </>
                            )}
                            {!page && paper !== '设定' && <p>暂无章节。告诉我故事方向，我会帮你拟好近期章纲。</p>}
                            {paper === '章纲' &&
                                book?.chapters.map((c) => (
                                    <button
                                        className="outline-row"
                                        key={c.node.id}
                                        disabled={busy}
                                        onClick={() => {
                                            setEditing(false);
                                            void studio.refresh(c.node.id);
                                            setPane('正文');
                                        }}
                                    >
                                        <strong>
                                            {c.node.title} · {c.state}
                                        </strong>
                                        <span>{c.node.summary || '待补充'}</span>
                                    </button>
                                ))}
                            {paper === '设定' && (
                                <>
                                    <h3>作者要求</h3>
                                    {!s.rules.length && <p>你可以在对话里告诉我需要长期遵循的要求。</p>}
                                    {s.rules.map((r, i) => (
                                        <div className="rule-row" key={i}>
                                            <div>
                                                <strong>
                                                    {{ book: '全书', volume: '本卷', chapter: '章节' }[r.scope]}　
                                                    {r.scope === 'chapter'
                                                        ? book?.chapters.find((c) => c.node.id === r.id)?.node
                                                              .title
                                                        : r.scope === 'volume'
                                                          ? book?.outline.volumes.find((c) => c.id === r.id)?.title
                                                          : ''}
                                                </strong>
                                                <p>{r.text}</p>
                                            </div>
                                            <button
                                                disabled={busy}
                                                aria-label="移除要求"
                                                onClick={() =>
                                                    studio.update({
                                                        rules: s.rules.filter((_, n) => n !== i),
                                                        undo: undefined,
                                                    })
                                                }
                                            >
                                                <X size={15} />
                                            </button>
                                        </div>
                                    ))}
                                    <button onClick={() => navigate('knowledge')}>查看知识图谱</button>
                                </>
                            )}
                        </div>
                    </section>
                )}
                <section className="studio-compose" aria-label="创作指引和输入框">
                    {(v.storageError || local?.status === 'error') && (
                        <p role="alert">本机存储失败，请先复制保留内容。</p>
                    )}
                    <div className="studio-tools">
                        <button aria-expanded={guide} onClick={() => setGuide(!guide)}>
                            <Compass size={15} />指引
                            <ChevronDown size={14} />
                        </button>
                        {guide && (
                            <div className="suggestions">
                                {busy || (!path && !pending) ? (
                                    suggestions.map((p, i) => (
                                        <button key={p} onClick={() => suggest(p)}>
                                            {!busy && (i ? <Lightbulb size={15} /> : <PenLine size={15} />)}
                                            {busy ? ['先别揭晓真相', '调整节奏'][i] : ['试写开篇', '聊聊灵感'][i]}
                                        </button>
                                    ))
                                ) : pending ? (
                                    <>
                                        <button onClick={() => submit('确认')}>
                                            {pending.kind === 'create'
                                                ? '确认创建'
                                                : pending.kind === 'memory'
                                                  ? '确认写入'
                                                  : pending.kind === 'plan'
                                                    ? '就这么改'
                                                    : '确认执行'}
                                        </button>
                                        <button onClick={() => submit('保留原版')}>放弃方案</button>
                                    </>
                                ) : (
                                    <>
                                        {!!book?.unlinked && (
                                            <button onClick={() => submit('关联原稿')}>关联原稿</button>
                                        )}
                                        {s.resume && <button onClick={() => submit('继续任务')}>继续任务</button>}
                                        {page?.ch.state === '定稿' ? (
                                            <button onClick={() => submit('提取记忆', 'memory')}>提取记忆</button>
                                        ) : (
                                            <button onClick={() => submit('接着写这一章', 'write')}>
                                                {text ? '继续写' : '写一章'}
                                            </button>
                                        )}
                                        {!!text && <button onClick={() => submit('看看正文')}>读稿</button>}
                                        {!!text && (
                                            <button onClick={() => submit('审阅当前章节', 'review')}>审稿</button>
                                        )}
                                        {!!text && page?.ch.state !== '定稿' && (
                                            <button onClick={() => submit('定稿', 'finalize')}>定稿</button>
                                        )}
                                        <button onClick={() => submit('规划近期剧情', 'plan')}>规划章纲</button>
                                        {s.undo && <button onClick={() => submit('撤销改线')}>撤销改线</button>}
                                        {s.previousDraft?.chapterId &&
                                            s.previousDraft.chapterId === page?.ch.node.id && (
                                                <button onClick={() => submit('恢复上一稿')}>恢复上一稿</button>
                                            )}
                                        <button onClick={() => submit('查看进度', 'progress')}>查看进度</button>
                                    </>
                                )}
                            </div>
                        )}
                    </div>
                    <div className="studio-input" data-busy={busy || undefined}>
                        <textarea
                            aria-label="和织梦对话"
                            rows={2}
                            ref={inputRef}
                            value={input}
                            maxLength={8000}
                            onChange={(e) => studio.store.setState({ input: e.target.value })}
                            placeholder={
                                busy
                                    ? '随时插话，补充要求或换个方向…'
                                    : pending
                                      ? '可以确认，也可以继续补充要求…'
                                      : path
                                        ? '接着写，或告诉我哪里需要调整…'
                                        : '说说故事想法，或直接让我建书…'
                            }
                            onKeyDown={(e) => {
                                if (
                                    e.key === 'Enter' &&
                                    !e.shiftKey &&
                                    !e.nativeEvent.isComposing &&
                                    e.keyCode !== 229 &&
                                    !matchMedia('(pointer:coarse)').matches
                                ) {
                                    e.preventDefault();
                                    send();
                                }
                            }}
                        />
                        <div className="studio-tools">
                            <span className="studio-status" role="status">
                                {busy && <TaskPulse />}
                                {stage ||
                                    (!v.ready
                                        ? '读取中'
                                        : pending
                                          ? '待确认'
                                          : editing
                                            ? '手动编辑中'
                                            : page
                                              ? '第 ' + page.ch.number + ' 章'
                                              : '可随时补充')}
                            </span>
                            {!busy && <span className="enter-hint"><CornerDownLeft size={13} /> 发送</span>}
                            {busy && (
                                <button onClick={() => submit('暂停')}>
                                    <Pause size={15} />
                                    暂停
                                </button>
                            )}
                            <button className="studio-submit" disabled={!v.ready || !input.trim()} onClick={send}>
                                {busy ? '插话' : '发送'}
                                <ArrowUp size={17} />
                            </button>
                        </div>
                    </div>
                </section>
            </div>
            {settings && (
                <aside className="studio-options">
                    <div className="studio-tools">
                        <strong>创作设置</strong>
                        <button className="to-editor" aria-label="关闭设置" onClick={() => setSettings(false)}>
                            <X size={18} />
                        </button>
                    </div>
                    <Preferences studio={studio} />
                </aside>
            )}
        </div>
    );
}
