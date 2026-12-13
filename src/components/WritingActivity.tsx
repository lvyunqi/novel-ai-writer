import { useEffect, useState } from 'react';
import { CheckCircle2, ChevronUp, CircleAlert, Loader2, Square } from 'lucide-react';
import type { AppRunRecord } from '../store';

const phases: Record<string, string> = {
    queued: '准备写作', context: '读取章节资料', thinking: '分析资料',
    validating: '核对生成结果', completed: '生成完成', failed: '生成失败',
    interrupted: '任务已中断', cancelled: '已停止', unsaved: '已生成 · 草稿保存失败',
};

function Duration({ run }: { run: AppRunRecord }) {
    const [now, setNow] = useState(Date.now);
    useEffect(() => {
        if (run.status !== 'running') return;
        const timer = window.setInterval(() => setNow(Date.now()), 1000);
        return () => window.clearInterval(timer);
    }, [run.status]);
    const end = run.status === 'running' ? now : Date.parse(run.updatedAt);
    const seconds = Math.max(0, Math.floor((run.metrics?.elapsed_ms ?? end - Date.parse(run.startedAt)) / 1000));
    return <span className="shrink-0 tabular-nums text-muted-foreground">{Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, '0')}</span>;
}

interface Props {
    run: AppRunRecord;
    cancelling: boolean;
    onStop: () => void;
    review?: string;
}

export function WritingActivity({ run, cancelling, onStop, review }: Props) {
    const [expanded, setExpanded] = useState(false);
    const { actions, metrics, stage, status } = run;
    const active = status === 'running';
    const title = stage === 'action' ? actions[actions.length - 1] : phases[stage];
    const tools = metrics?.tool_results ?? [];
    const sources = metrics?.sources ?? [];
    return (
        <section aria-label="写作任务" className="mt-2 shrink-0 rounded-xl border border-border/70 bg-card text-xs">
            <div className="flex items-center gap-2 px-2">
                <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}
                    className="flex min-h-11 min-w-0 flex-1 items-center gap-2 px-1 text-left">
                    {active ? <Loader2 className="h-4 w-4 shrink-0 animate-spin text-primary motion-reduce:animate-none" />
                        : status === 'completed' ? <CheckCircle2 className="h-4 w-4 shrink-0 text-emerald-500" />
                            : <CircleAlert className="h-4 w-4 shrink-0 text-amber-500" />}
                    <span role="status" className="min-w-0 flex-1 truncate font-medium">{title || '写作任务'}</span>
                    <Duration run={run} />
                    <ChevronUp aria-hidden className={'h-4 w-4 shrink-0 ' + (expanded ? 'rotate-180' : '')} />
                </button>
                {active && <button type="button" className="flex min-h-11 shrink-0 items-center gap-1 px-2 text-destructive disabled:opacity-60"
                    onClick={onStop} disabled={cancelling || stage === 'validating'}>
                    <Square className="h-3 w-3" />{cancelling ? '停止中' : '停止'}
                </button>}
            </div>
            {expanded && <div className="max-h-[32dvh] space-y-3 overflow-y-auto overscroll-contain border-t border-border/60 p-3 leading-relaxed [overflow-wrap:anywhere]">
                {active && <p className="text-muted-foreground">{run.mode === 'quality-repair' ? '按质检意见修订' : '生成章节'} · 可切换页面，完成后写入草稿。</p>}
                {status === 'interrupted' && <p>未能恢复完整结果。请重新确认本章契约后重试。</p>}
                {status === 'unsaved' && <p>生成结果未能写入本地草稿，请在退出前重试或手动保存正文。</p>}
                {status === 'cancelled' && <p>已保留原稿。</p>}
                {run.error && <p className="text-destructive">{run.error}</p>}
                {actions.length > 0 && <ol className="ml-2 space-y-2 border-l border-border pl-4">
                    {actions.map((action, i) => <li key={i} className="relative text-muted-foreground">
                        <span className="absolute -left-[1.22rem] top-1.5 h-1.5 w-1.5 rounded-full bg-primary" />
                        {action}
                    </li>)}
                </ol>}
                {metrics && <>
                    <div className="flex flex-wrap gap-x-4 gap-y-1 text-muted-foreground">
                        <span>{metrics.resumed ? '续查' : '查证'} {metrics.research_rounds} 轮</span>
                        <span>工具成功 {tools.filter(Boolean).length}/{tools.length}</span>
                        <span>压缩上下文 {metrics.compacted} 次</span>
                        <span>Token {metrics.total_tokens?.toLocaleString() ?? '未完整上报'}</span>
                    </div>
                    {sources.length > 0 && <div>
                        <h4 className="mb-1 font-medium">已核实的原文位置</h4>
                        {sources.map((s, i) => <p key={i} className="text-muted-foreground">{s.source} · 第 {s.line_start}–{s.line_end} 行</p>)}
                    </div>}
                    <p>{review} · {metrics.revised ? '采用修订稿' : metrics.revision_attempted ? '复核后保留初稿' : '未自动修订'}</p>
                </>}
            </div>}
        </section>
    );
}
