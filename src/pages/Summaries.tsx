import { useState, useEffect, useMemo } from 'react'
import { motion, AnimatePresence } from 'framer-motion'
import {
    ScrollText,
    ChevronRight,
    ChevronDown,
    Zap,
    CheckCircle2,
    Loader2,
    Layers,
    History,
    FileText,
    ArrowRight,
    Target,
    Users,
    HelpCircle,
    MapPinned,
    Palette,
    ShieldCheck,
    Combine,
    ListChecks,
    type LucideIcon
} from 'lucide-react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useAppStore } from '../store'
import { cn } from '../lib/utils'
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders'
import { isMobilePlatform } from '../lib/platform'

interface TieredSummary {
    id: string
    volume: string
    tier: number
    start_chapter: number
    end_chapter: number
    title: string
    content: string
    created_at: string
    sub_summary_ids: string[]
    updated_at?: string
    source_refs?: string[]
    source_hash?: string
    status?: string
    stale_reason?: string | null
    structured?: StructuredArcSummary | null
}

interface StructuredArcSummary {
    schema_version?: number
    narrative_progress?: string[]
    character_state_changes?: string[]
    unresolved_hooks?: string[]
    resolved_hooks?: string[]
    timeline_and_locations?: string[]
    tonal_continuity?: string[]
    continuity_constraints?: string[]
    parent_merge_notes?: string[]
    next_writing_focus?: string[]
}

interface OutlineNode {
    id: string
    title: string
    type: 'volume' | 'chapter' | 'section'
    children?: OutlineNode[]
}

interface SummarySlot {
    exists: boolean
    dirty: boolean
    summary?: TieredSummary
}

interface VolumeSummaryStatus {
    t1: SummarySlot[]
    t2: SummarySlot
    t3: SummarySlot
    dirtyCount: number
}

const isDirtySummary = (summary?: TieredSummary | null) =>
    summary?.status === 'stale' || summary?.status === 'missing_source'

const summarySlot = (summary?: TieredSummary): SummarySlot => ({
    exists: Boolean(summary),
    dirty: isDirtySummary(summary),
    summary
})

const hasStructuredSummary = (summary?: StructuredArcSummary | null) => {
    if (!summary) return false
    return [
        summary.narrative_progress,
        summary.character_state_changes,
        summary.unresolved_hooks,
        summary.resolved_hooks,
        summary.timeline_and_locations,
        summary.tonal_continuity,
        summary.continuity_constraints,
        summary.parent_merge_notes,
        summary.next_writing_focus
    ].some(items => (items || []).length > 0)
}

export default function Summaries() {
    const { projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmMaxTokens } = useAppStore()
    const isMobile = isMobilePlatform()
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint)
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint)
    const [summaries, setSummaries] = useState<TieredSummary[]>([])
    const [outline, setOutline] = useState<OutlineNode[]>([])
    const [loading, setLoading] = useState(true)
    const [selectedSummary, setSelectedSummary] = useState<TieredSummary | null>(null)
    const [isGenerating, setIsGenerating] = useState(false)
    const [genProgress, setGenProgress] = useState('')
    const [genLogs, setGenLogs] = useState<string[]>([])
    const [expandedVolumes, setExpandedVolumes] = useState<string[]>([])

    const applySummaries = (nextSummaries: TieredSummary[]) => {
        setSummaries(nextSummaries)
        setSelectedSummary(prev => {
            if (!prev) return prev
            return nextSummaries.find(s => s.id === prev.id) || nextSummaries.find(s =>
                s.volume === prev.volume &&
                s.tier === prev.tier &&
                s.start_chapter === prev.start_chapter &&
                s.end_chapter === prev.end_chapter
            ) || prev
        })
    }

    const loadData = async () => {
        if (!projectPath) return
        setLoading(true)
        try {
            const [sumRes, outRes] = await Promise.all([
                invoke('list_summaries', { projectPath }) as Promise<TieredSummary[]>,
                invoke('load_outline', { projectPath }) as Promise<any>
            ])
            applySummaries(sumRes)
            const outlineData = outRes.data ? JSON.parse(outRes.data) : { volumes: [] }
            const volumes = outlineData.volumes || []
            setOutline(volumes)

            // 默认展开第一个卷
            if (volumes.length > 0) {
                setExpandedVolumes([volumes[0].id])
            }
        } catch (err) {
            console.error('Failed to load summary data:', err)
        } finally {
            setLoading(false)
        }
    }

    useEffect(() => {
        loadData()
    }, [projectPath])

    // 计算状态：哪些章节范围还需要 T1 总结
    const summaryStatus = useMemo(() => {
        const statusMap: Record<string, VolumeSummaryStatus> = {}

        outline.forEach(vol => {
            if (vol.type !== 'volume') return
            const chapters = vol.children || []
            const totalChapters = chapters.length
            const volumeSummaries = summaries.filter(s => s.volume === vol.title)
            const t1Status = Array.from({ length: Math.ceil(totalChapters / 5) }, (_, index) => {
                const start = index * 5 + 1
                const end = Math.min((index + 1) * 5, totalChapters)
                const found = volumeSummaries.find(s =>
                    s.tier === 1 &&
                    s.start_chapter === start &&
                    s.end_chapter === end
                ) || volumeSummaries.find(s =>
                    s.tier === 1 &&
                    s.start_chapter === start
                )
                return summarySlot(found)
            })

            const t2 = summarySlot(volumeSummaries.find(s => s.tier === 2))
            const t3 = summarySlot(volumeSummaries.find(s => s.tier === 3))

            statusMap[vol.id] = {
                t1: t1Status,
                t2,
                t3,
                dirtyCount: [...t1Status, t2, t3].filter(slot => slot.dirty).length
            }
        })
        return statusMap
    }, [outline, summaries])

    const toggleVolume = (id: string) => {
        setExpandedVolumes(prev =>
            prev.includes(id) ? prev.filter(v => v !== id) : [...prev, id]
        )
    }

    const handleAutoOrchestrate = async (volTitle: string) => {
        setIsGenerating(true)
        setGenLogs([])
        setGenProgress('正在扫描剧情断点...')

        const unlisten = await listen<string>('kb-extract-progress', (event) => {
            const payload = event.payload
            if (payload.includes('🧠') || payload.includes('🔍')) {
                setGenLogs(prev => [payload, ...prev].slice(0, 10))
            } else {
                setGenProgress(payload)
            }
        })

        try {
            // 自动化编排逻辑：
            // 1. 缺失或过期的 T1 直接重算
            // 2. 任意 T1 更新后强制重算 T2，避免父级摘要继续引用旧子摘要
            // 3. T2 更新或 T3 自身过期时重算 T3

            const vol = outline.find(v => v.title === volTitle)
            if (!vol) throw new Error('Volume not found')

            const chapters = vol.children || []
            const numT1Groups = Math.ceil(chapters.length / 5)

            let currentSummaries = [...summaries]
            let regeneratedCount = 0
            let t1Regenerated = false
            let t2Regenerated = false

            const reloadSummaries = async () => {
                const updated = await invoke<TieredSummary[]>('list_summaries', { projectPath })
                currentSummaries = updated
                applySummaries(updated)
            }

            // Step 1: 扫描并生成缺失/过期的 T1
            for (let i = 0; i < numT1Groups; i++) {
                const start = i * 5 + 1
                const end = Math.min((i + 1) * 5, chapters.length)

                const exists = currentSummaries.find(s =>
                    s.volume === volTitle &&
                    s.tier === 1 &&
                    s.start_chapter === start &&
                    s.end_chapter === end
                ) || currentSummaries.find(s =>
                    s.volume === volTitle && s.tier === 1 && s.start_chapter === start
                )

                if (!exists || isDirtySummary(exists)) {
                    setGenProgress(exists
                        ? `正在重算过期 T1 简报：第 ${start}~${end} 章...`
                        : `正在提炼 T1 简报：第 ${start}~${end} 章...`
                    )
                    await invoke('generate_tiered_summary', {
                        projectPath,
                        volume: volTitle,
                        tier: 1,
                        startChapter: start,
                        endChapter: end,
                        subSummaryIds: [],
                        endpoint: fallbackEndpoint,
                        apiKey: llmApiKey,
                        model: llmModel || fallbackModel,
                        proxyEnabled: llmProxyEnabled,
                        proxyUrl: llmProxyUrl,
                        maxTokens: normalizeMaxTokens(llmMaxTokens)
                    })
                    t1Regenerated = true
                    regeneratedCount += 1
                    // 重新加载并更新局部数据缓存
                    await reloadSummaries()
                }
            }

            // Step 2: 聚合 T2。子摘要变化会影响父级摘要，所以 T1 重算后也需要刷新 T2。
            const t1Ids = currentSummaries
                .filter(s => s.volume === volTitle && s.tier === 1)
                .sort((a, b) => a.start_chapter - b.start_chapter)
                .map(s => s.id)

            if (t1Ids.length >= 2) { // 降低门槛：只要有两组 T1 (即10章) 就生成 T2
                const t2Exists = currentSummaries.find(s => s.volume === volTitle && s.tier === 2)
                if (!t2Exists || isDirtySummary(t2Exists) || t1Regenerated) {
                    setGenProgress(t2Exists
                        ? '一级简报已变化，正在刷新 Tier 2 卷期提纲...'
                        : '所有一级简报已就绪，正在递归生成 Tier 2 卷期提纲...'
                    )
                    await invoke('generate_tiered_summary', {
                        projectPath,
                        volume: volTitle,
                        tier: 2,
                        startChapter: 1,
                        endChapter: chapters.length,
                        subSummaryIds: t1Ids,
                        endpoint: fallbackEndpoint,
                        apiKey: llmApiKey,
                        model: llmModel || fallbackModel,
                        proxyEnabled: llmProxyEnabled,
                        proxyUrl: llmProxyUrl,
                        maxTokens: normalizeMaxTokens(llmMaxTokens)
                    })
                    t2Regenerated = true
                    regeneratedCount += 1
                    await reloadSummaries()
                }
            }

            // Step 3: 聚合 T3
            const t2Ids = currentSummaries
                .filter(s => s.volume === volTitle && s.tier === 2)
                .sort((a, b) => a.start_chapter - b.start_chapter)
                .map(s => s.id)

            if (t2Ids.length > 0) {
                const t3Exists = currentSummaries.find(s => s.volume === volTitle && s.tier === 3)
                if (!t3Exists || isDirtySummary(t3Exists) || t2Regenerated) {
                    setGenProgress(t3Exists
                        ? '卷期提纲已变化，正在刷新终极卷宗 (Tier 3)...'
                        : '正在铸就终极卷宗 (Tier 3)...'
                    )
                    await invoke('generate_tiered_summary', {
                        projectPath,
                        volume: volTitle,
                        tier: 3,
                        startChapter: 1,
                        endChapter: chapters.length,
                        subSummaryIds: t2Ids,
                        endpoint: fallbackEndpoint,
                        apiKey: llmApiKey,
                        model: llmModel || fallbackModel,
                        proxyEnabled: llmProxyEnabled,
                        proxyUrl: llmProxyUrl,
                        maxTokens: normalizeMaxTokens(llmMaxTokens)
                    })
                    regeneratedCount += 1
                    await reloadSummaries()
                }
            }

            setGenProgress(regeneratedCount > 0 ? `编排任务已完成，更新 ${regeneratedCount} 个摘要节点。` : '摘要链已是最新状态。')
            setTimeout(() => setIsGenerating(false), 2000)

        } catch (err: any) {
            setGenProgress(`失败: ${err.message || err}`)
            setTimeout(() => setIsGenerating(false), 4000)
        } finally {
            if (unlisten) unlisten()
        }
    }

    return (
        <div className={cn(
            "h-full min-h-0 flex flex-col overflow-hidden",
            isMobile ? "gap-3 pb-2" : "space-y-6"
        )}>
            {/* Header */}
            <div className={cn(
                "glass-panel rounded-2xl shadow-lg border-primary/10 shrink-0",
                isMobile ? "flex flex-col items-stretch gap-3 p-3 rounded-xl" : "flex items-center justify-between p-6"
            )}>
                <div className={cn("flex items-center", isMobile ? "gap-3" : "gap-4")}>
                    <div className={cn("bg-primary/10 rounded-xl shrink-0", isMobile ? "p-2" : "p-3")}>
                        <Layers className={cn("text-primary", isMobile ? "w-5 h-5" : "w-8 h-8")} />
                    </div>
                    <div className="min-w-0">
                        <h1 className={cn("font-bold tracking-tight", isMobile ? "text-lg" : "text-2xl")}>剧情简报与层级索引</h1>
                        <p className={cn("text-muted-foreground", isMobile ? "text-xs leading-snug" : "text-sm")}>通过三级金字塔模型，为 AI 打造跨越整卷的纵向记忆</p>
                    </div>
                </div>
                <div className={cn("flex items-center gap-3", isMobile && "justify-end")}>
                    <div className={cn(
                        "text-right bg-muted/30 rounded-full border border-border/50",
                        isMobile ? "px-3 py-1" : "mr-4 px-4 py-1.5"
                    )}>
                        <span className="text-xs text-muted-foreground">累计摘要: </span>
                        <span className="text-sm font-bold text-primary">{summaries.length}</span>
                    </div>
                </div>
            </div>

            <div className={cn(
                "flex-1 min-h-0 flex overflow-hidden",
                isMobile ? "flex-col gap-3" : "gap-6"
            )}>
                {/* Left: Tier Tree View */}
                <div className={cn(
                    "glass-panel rounded-2xl flex flex-col overflow-hidden border-border/40 shadow-xl min-h-0",
                    isMobile ? "w-full max-h-[34vh] rounded-xl shrink-0" : "w-80"
                )}>
                    <div className={cn("border-b border-border/50 bg-muted/20 flex items-center justify-between", isMobile ? "p-3" : "p-4")}>
                        <span className="text-xs font-bold uppercase tracking-widest text-muted-foreground">时序层级树</span>
                        <History className="w-4 h-4 text-muted-foreground/50" />
                    </div>

                    <div className={cn("flex-1 min-h-0 overflow-y-auto custom-scrollbar", isMobile ? "p-3" : "p-4")}>
                        {outline.map(vol => {
                            const volStatus = summaryStatus[vol.id]
                            const dirtyCount = volStatus?.dirtyCount || 0
                            return (
                                <div key={vol.id} className="mb-6">
                                    <div className="w-full flex items-center group py-2 px-1 hover:bg-primary/5 rounded-lg transition-colors mb-2">
                                        <button
                                            type="button"
                                            onClick={() => toggleVolume(vol.id)}
                                            className="flex min-w-0 flex-1 items-center text-left"
                                        >
                                            {expandedVolumes.includes(vol.id) ? <ChevronDown className="w-4 h-4 mr-2 text-primary shrink-0" /> : <ChevronRight className="w-4 h-4 mr-2 shrink-0" />}
                                            <span className="font-bold text-sm truncate">{vol.title}</span>
                                        </button>
                                        {dirtyCount > 0 && (
                                            <span className="ml-2 rounded-full border border-amber-500/25 bg-amber-500/10 px-2 py-0.5 text-[10px] font-bold text-amber-600">
                                                过期 {dirtyCount}
                                            </span>
                                        )}
                                        <button
                                            type="button"
                                            onClick={() => handleAutoOrchestrate(vol.title)}
                                            disabled={isGenerating}
                                            className={cn(
                                                "ml-2 flex shrink-0 items-center gap-1 rounded-full px-2 py-1 text-[10px] font-bold transition-all",
                                                dirtyCount > 0
                                                    ? "bg-amber-500/10 text-amber-600 hover:bg-amber-500/20"
                                                    : "text-muted-foreground opacity-100 hover:bg-primary/10 hover:text-primary md:opacity-0 md:group-hover:opacity-100",
                                                isGenerating && "cursor-wait opacity-60"
                                            )}
                                            title={dirtyCount > 0 ? '重算过期摘要链' : '自动补全摘要链'}
                                        >
                                            {isGenerating ? <Loader2 className="w-3 h-3 animate-spin" /> : <Zap className="w-3 h-3" />}
                                            <span>{dirtyCount > 0 ? '重算' : '编排'}</span>
                                        </button>
                                    </div>

                                <AnimatePresence>
                                    {expandedVolumes.includes(vol.id) && (
                                        <motion.div
                                            initial={{ height: 0, opacity: 0 }}
                                            animate={{ height: 'auto', opacity: 1 }}
                                            exit={{ height: 0, opacity: 0 }}
                                            className="ml-4 pl-4 border-l-2 border-primary/10 overflow-hidden space-y-3"
                                        >
                                            {/* Tier 3 node */}
                                            <SummaryNode
                                                tier={3}
                                                slot={volStatus?.t3}
                                                onClick={() => {
                                                    const s = summaries.find(s => s.volume === vol.title && s.tier === 3)
                                                    if (s) setSelectedSummary(s)
                                                }}
                                            />

                                            {/* Tier 2 node */}
                                            <SummaryNode
                                                tier={2}
                                                slot={volStatus?.t2}
                                                onClick={() => {
                                                    const s = summaries.find(s => s.volume === vol.title && s.tier === 2)
                                                    if (s) setSelectedSummary(s)
                                                }}
                                            />

                                            {/* Tier 1 nodes (grouped by 5) */}
                                            <div className="pt-2">
                                                <div className="text-[10px] font-bold text-muted-foreground/60 mb-2 mt-1">TIER 1 碎片</div>
                                                <div className="grid grid-cols-5 gap-2">
                                                    {volStatus?.t1.map((slot, idx) => (
                                                        <button
                                                            key={idx}
                                                            onClick={() => {
                                                                const s = slot.summary || summaries.find(s =>
                                                                    s.volume === vol.title &&
                                                                    s.tier === 1 &&
                                                                    s.start_chapter === (idx * 5 + 1)
                                                                )
                                                                if (s) setSelectedSummary(s)
                                                            }}
                                                            disabled={!slot.exists}
                                                            className={cn(
                                                                "w-full aspect-square rounded-md flex items-center justify-center transition-all border",
                                                                slot.exists && !slot.dirty && "bg-primary/20 border-primary/30 text-primary shadow-sm shadow-primary/10",
                                                                slot.exists && slot.dirty && slot.summary?.status === 'stale' && "bg-red-500/10 border-red-500/30 text-red-600 shadow-sm shadow-red-500/10",
                                                                slot.exists && slot.dirty && slot.summary?.status === 'missing_source' && "bg-amber-500/10 border-amber-500/30 text-amber-600 shadow-sm shadow-amber-500/10",
                                                                !slot.exists && "bg-muted/30 border-border/50 text-muted-foreground/30 hover:bg-muted/50"
                                                            )}
                                                            title={`第 ${idx * 5 + 1} ~ ${Math.min((idx + 1) * 5, (vol.children?.length || 0))} 章`}
                                                        >
                                                            {slot.exists ? <CheckCircle2 className="w-3.5 h-3.5" /> : idx + 1}
                                                        </button>
                                                    ))}
                                                </div>
                                            </div>
                                        </motion.div>
                                    )}
                                </AnimatePresence>
                                </div>
                            )
                        })}
                    </div>

                    <div className={cn("bg-muted/10 border-t border-border/50", isMobile ? "p-3" : "p-4")}>
                        <button
                            onClick={() => loadData()}
                            className="w-full flex items-center justify-center gap-2 py-2 text-xs font-medium text-muted-foreground hover:text-primary transition-colors hover:bg-primary/5 rounded-lg"
                        >
                            <Loader2 className={cn("w-3 h-3", loading && "animate-spin")} />
                            刷新简报数据
                        </button>
                    </div>
                </div>

                {/* Right: Content View */}
                <div className={cn(
                    "flex-1 min-h-0 glass-panel rounded-2xl flex flex-col overflow-hidden border-border/40 shadow-xl relative",
                    isMobile && "rounded-xl min-h-[42vh]"
                )}>
                    {!selectedSummary ? (
                        <div className={cn(
                            "flex-1 min-h-0 flex flex-col items-center justify-center text-muted-foreground text-center",
                            isMobile ? "px-5 py-8" : "px-12"
                        )}>
                            <div className={cn("bg-muted/20 rounded-full flex items-center justify-center mb-6", isMobile ? "w-14 h-14" : "w-20 h-20")}>
                                <ScrollText className={cn("opacity-20", isMobile ? "w-7 h-7" : "w-10 h-10")} />
                            </div>
                            <h3 className={cn("font-bold text-foreground/80 mb-2", isMobile ? "text-lg" : "text-xl")}>未选择内容</h3>
                            <p className={cn("max-w-xs leading-relaxed", isMobile ? "text-xs" : "text-sm")}>
                                请在左侧时序层级中选择一份摘要，或点击 <Zap className="w-3 h-3 inline text-amber-500" /> 进行自动化编排提炼。
                            </p>
                        </div>
                    ) : (
                        <motion.div
                            key={selectedSummary.id}
                            initial={{ opacity: 0, y: 10 }}
                            animate={{ opacity: 1, y: 0 }}
                            className="flex-1 min-h-0 flex flex-col"
                        >
                            <div className={cn("border-b border-border/50 shrink-0", isMobile ? "p-4" : "p-8")}>
                                <div className={cn("flex items-center gap-3", isMobile ? "mb-3 flex-wrap" : "mb-4")}>
                                    <TierBadge tier={selectedSummary.tier} />
                                    <SummaryStatusBadge status={selectedSummary.status} />
                                    {hasStructuredSummary(selectedSummary.structured) && (
                                        <span className="px-2.5 py-1 rounded-md text-[10px] font-bold border bg-primary/10 text-primary border-primary/20">
                                            结构化
                                        </span>
                                    )}
                                    <span className="text-xs text-muted-foreground font-mono">{selectedSummary.created_at}</span>
                                </div>
                                <h2 className={cn(
                                    "font-bold tracking-tight mb-2 underline decoration-primary/20 underline-offset-8",
                                    isMobile ? "text-xl decoration-2 leading-snug" : "text-3xl decoration-4"
                                )}>
                                    {selectedSummary.title}
                                </h2>
                                <p className="text-muted-foreground text-sm">
                                    范围: 第 {selectedSummary.start_chapter} 至 {selectedSummary.end_chapter} 章
                                </p>
                                {selectedSummary.stale_reason && (
                                    <p className="mt-2 rounded-lg border border-amber-500/25 bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">
                                        {selectedSummary.stale_reason}
                                    </p>
                                )}
                            </div>
                            <div className={cn(
                                "flex-1 min-h-0 overflow-y-auto overscroll-contain custom-scrollbar",
                                isMobile ? "p-4 pb-[calc(1rem+env(safe-area-inset-bottom))]" : "p-8"
                            )}>
                                <SummaryStructuredPanel structured={selectedSummary.structured} />
                                <div className="markdown-content prose prose-sm dark:prose-invert max-w-none">
                                    {selectedSummary.content.split('\n').map((line, i) => {
                                        if (line.startsWith('## ')) return <h3 key={i} className="text-xl font-bold mt-8 mb-4 flex items-center"><ArrowRight className="w-4 h-4 mr-2 text-primary" />{line.slice(3)}</h3>
                                        return <p key={i} className="mb-4 text-foreground/80 leading-loose">{line}</p>
                                    })}
                                </div>
                            </div>
                        </motion.div>
                    )}

                    {/* Mask for Generation */}
                    <AnimatePresence>
                        {isGenerating && (
                            <motion.div
                                initial={{ opacity: 0 }}
                                animate={{ opacity: 1 }}
                                exit={{ opacity: 0 }}
                                className={cn(
                                    "absolute inset-0 bg-background/90 backdrop-blur-xl flex flex-col items-center justify-center z-50",
                                    isMobile ? "p-5" : "p-12"
                                )}
                            >
                                <div className="max-w-md w-full flex flex-col items-center">
                                    <div className={cn("relative", isMobile ? "mb-5" : "mb-8")}>
                                        <motion.div
                                            animate={{ rotate: 360 }}
                                            transition={{ duration: 4, repeat: Infinity, ease: "linear" }}
                                            className={cn("border-4 border-dashed border-primary/30 rounded-full", isMobile ? "w-16 h-16" : "w-24 h-24")}
                                        />
                                        <div className="absolute inset-0 flex items-center justify-center">
                                            <Zap className={cn("text-amber-500 animate-pulse", isMobile ? "w-7 h-7" : "w-10 h-10")} />
                                        </div>
                                    </div>

                                    <h3 className={cn("font-bold text-white tracking-widest mb-4", isMobile ? "text-lg" : "text-2xl")}>智能编排中...</h3>

                                    <motion.div
                                        className="px-6 py-3 bg-primary/10 border border-primary/20 rounded-xl text-primary text-sm font-medium animate-pulse mb-6 text-center w-full"
                                    >
                                        {genProgress}
                                    </motion.div>

                                    {genLogs.length > 0 && (
                                        <div className="w-full bg-black/60 border border-primary/20 rounded-xl p-4 max-h-48 overflow-y-auto custom-scrollbar font-mono text-[10px] space-y-2 text-left">
                                            {genLogs.map((log, i) => (
                                                <div key={i} className="flex gap-2">
                                                    <span className="text-primary/50 shrink-0">&gt;</span>
                                                    <span className="text-foreground/90 break-all">{log}</span>
                                                </div>
                                            ))}
                                        </div>
                                    )}

                                    <p className="mt-8 text-muted-foreground text-[10px] uppercase tracking-widest opacity-50">
                                        Agentic Summarizer is refining storyline arc hierarchical indexes...
                                    </p>
                                </div>
                            </motion.div>
                        )}
                    </AnimatePresence>
                </div>
            </div>
        </div>
    )
}

function SummaryNode({ tier, slot, onClick }: { tier: number, slot?: SummarySlot, onClick: () => void }) {
    const labels = [null, '碎片简报', '卷期提纲', '终极卷宗']
    const icons = [null, ScrollText, Layers, FileText]
    const Icon = icons[tier]!
    const active = Boolean(slot?.exists)
    const dirty = Boolean(slot?.dirty)
    const missingSource = slot?.summary?.status === 'missing_source'

    return (
        <button
            onClick={onClick}
            disabled={!active}
            className={cn(
                "w-full flex items-center gap-3 p-3 rounded-xl border transition-all relative overflow-hidden group",
                active && !dirty && "bg-muted/30 border-border/50 hover:border-primary/50 hover:shadow-lg",
                active && dirty && missingSource && "bg-amber-500/10 border-amber-500/25 hover:border-amber-500/50",
                active && dirty && !missingSource && "bg-red-500/10 border-red-500/25 hover:border-red-500/50",
                !active && "opacity-40 grayscale cursor-not-allowed border-dashed border-border"
            )}
        >
            <div className={cn(
                "p-2 rounded-lg transition-colors",
                active && !dirty && "bg-primary/10 text-primary",
                active && dirty && missingSource && "bg-amber-500/10 text-amber-600",
                active && dirty && !missingSource && "bg-red-500/10 text-red-600",
                !active && "bg-muted text-muted-foreground"
            )}>
                <Icon className="w-4 h-4" />
            </div>
            <div className="text-left flex-1 min-w-0">
                <div className="text-[10px] uppercase font-bold tracking-tighter opacity-50">Tier {tier}</div>
                <div className="text-xs font-bold truncate">{labels[tier]}</div>
            </div>
            {active && dirty && (
                <span className={cn(
                    "shrink-0 rounded-full px-2 py-0.5 text-[10px] font-bold",
                    missingSource ? "bg-amber-500/10 text-amber-600" : "bg-red-500/10 text-red-600"
                )}>
                    {missingSource ? '缺源' : '过期'}
                </span>
            )}
            {active && !dirty && <CheckCircle2 className="w-4 h-4 text-primary shrink-0 opacity-50 group-hover:opacity-100 transition-opacity" />}
        </button>
    )
}

function SummaryStructuredPanel({ structured }: { structured?: StructuredArcSummary | null }) {
    if (!hasStructuredSummary(structured)) return null

    const sections = [
        { key: 'narrative_progress', title: '剧情进展', icon: Target, tone: 'text-blue-600 bg-blue-500/10 border-blue-500/20', items: structured?.narrative_progress || [] },
        { key: 'character_state_changes', title: '人物变化', icon: Users, tone: 'text-emerald-600 bg-emerald-500/10 border-emerald-500/20', items: structured?.character_state_changes || [] },
        { key: 'unresolved_hooks', title: '未闭合伏笔', icon: HelpCircle, tone: 'text-amber-600 bg-amber-500/10 border-amber-500/20', items: structured?.unresolved_hooks || [] },
        { key: 'resolved_hooks', title: '已闭合伏笔', icon: CheckCircle2, tone: 'text-teal-600 bg-teal-500/10 border-teal-500/20', items: structured?.resolved_hooks || [] },
        { key: 'timeline_and_locations', title: '时间地点', icon: MapPinned, tone: 'text-cyan-600 bg-cyan-500/10 border-cyan-500/20', items: structured?.timeline_and_locations || [] },
        { key: 'tonal_continuity', title: '风格语气', icon: Palette, tone: 'text-fuchsia-600 bg-fuchsia-500/10 border-fuchsia-500/20', items: structured?.tonal_continuity || [] },
        { key: 'continuity_constraints', title: '连续性约束', icon: ShieldCheck, tone: 'text-red-600 bg-red-500/10 border-red-500/20', items: structured?.continuity_constraints || [] },
        { key: 'parent_merge_notes', title: '父级合并', icon: Combine, tone: 'text-indigo-600 bg-indigo-500/10 border-indigo-500/20', items: structured?.parent_merge_notes || [] },
        { key: 'next_writing_focus', title: '下一步焦点', icon: ListChecks, tone: 'text-primary bg-primary/10 border-primary/20', items: structured?.next_writing_focus || [] },
    ].filter(section => section.items.length > 0)

    return (
        <div className="mb-8">
            <div className="mb-4 flex items-center justify-between gap-3">
                <h3 className="text-sm font-bold text-foreground">结构化弧摘要</h3>
                <span className="shrink-0 rounded-full border border-border/60 bg-muted/30 px-2.5 py-1 text-[10px] font-bold text-muted-foreground">
                    v{structured?.schema_version || 1}
                </span>
            </div>
            <div className="grid grid-cols-1 gap-3 xl:grid-cols-2">
                {sections.map(section => (
                    <StructuredSummarySection
                        key={section.key}
                        title={section.title}
                        icon={section.icon}
                        tone={section.tone}
                        items={section.items}
                    />
                ))}
            </div>
        </div>
    )
}

function StructuredSummarySection({
    title,
    icon: Icon,
    tone,
    items,
}: {
    title: string
    icon: LucideIcon
    tone: string
    items: string[]
}) {
    return (
        <section className="rounded-xl border border-border/50 bg-muted/15 p-4">
            <div className="mb-3 flex items-center gap-2">
                <span className={cn("flex h-7 w-7 items-center justify-center rounded-lg border", tone)}>
                    <Icon className="h-3.5 w-3.5" />
                </span>
                <span className="text-xs font-bold text-foreground">{title}</span>
                <span className="ml-auto text-[10px] font-medium text-muted-foreground">{items.length}</span>
            </div>
            <ul className="space-y-2">
                {items.map((item, index) => (
                    <li key={`${title}-${index}`} className="flex gap-2 text-xs leading-relaxed text-foreground/80">
                        <span className="mt-2 h-1 w-1 shrink-0 rounded-full bg-primary/60" />
                        <span className="min-w-0 break-words">{item}</span>
                    </li>
                ))}
            </ul>
        </section>
    )
}

function TierBadge({ tier }: { tier: number }) {
    const colors = [null, 'bg-blue-500/10 text-blue-500 border-blue-500/20', 'bg-indigo-500/10 text-indigo-500 border-indigo-500/20', 'bg-amber-500/10 text-amber-500 border-amber-500/20']
    const labels = [null, 'T1 · 碎片', 'T2 · 提纲', 'T3 · 卷宗']
    return (
        <span className={cn("px-2.5 py-1 rounded-md text-[10px] font-black tracking-tighter border", colors[tier])}>
            {labels[tier]}
        </span>
    )
}

function SummaryStatusBadge({ status }: { status?: string }) {
    const normalized = status || 'unknown'
    const labelMap: Record<string, string> = {
        fresh: '已同步',
        stale: '已过期',
        missing_source: '缺来源',
        unknown: '未校验',
    }
    const colorMap: Record<string, string> = {
        fresh: 'bg-emerald-500/10 text-emerald-600 border-emerald-500/20',
        stale: 'bg-red-500/10 text-red-600 border-red-500/20',
        missing_source: 'bg-amber-500/10 text-amber-600 border-amber-500/20',
        unknown: 'bg-muted/40 text-muted-foreground border-border/60',
    }
    return (
        <span className={cn(
            "px-2.5 py-1 rounded-md text-[10px] font-bold border",
            colorMap[normalized] || colorMap.unknown
        )}>
            {labelMap[normalized] || normalized}
        </span>
    )
}
