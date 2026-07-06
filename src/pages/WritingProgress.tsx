import React, { useState, useEffect, useMemo } from 'react';
import { motion } from 'framer-motion';
import {
    BookOpen, FileText, TrendingUp, Clock, Sparkles,
    Loader2, BarChart3, RefreshCw, Activity, Cpu, Gauge
} from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { useAppStore } from '../store';
import { cn } from '../lib/utils';
import {
    AreaChart, Area, XAxis, YAxis, CartesianGrid, Tooltip, ResponsiveContainer,
    BarChart, Bar, Cell
} from 'recharts';

/**
 * 写作统计数据接口
 */
interface DailyStat {
    date: string;
    word_count: number;
}

interface VolumeStat {
    name: string;
    completed_chapters: number;
    total_chapters: number;
    word_count: number;
}

interface DailyTokenUsage {
    date: string;
    request_count: number;
    prompt_tokens: number;
    completion_tokens: number;
    total_tokens: number;
    cache_read_tokens: number;
    cached_tokens: number;
    cache_miss_tokens: number;
    cache_write_tokens: number;
}

interface TokenUsageSummary {
    request_count: number;
    total_prompt_tokens: number;
    total_completion_tokens: number;
    total_tokens: number;
    total_cache_read_tokens: number;
    total_cached_tokens: number;
    total_cache_miss_tokens: number;
    total_cache_write_tokens: number;
    total_reasoning_tokens: number;
    cache_hit_ratio: number;
    today_total_tokens: number;
    today_cache_read_tokens: number;
    today_cached_tokens: number;
    today_cache_miss_tokens: number;
    today_cache_write_tokens: number;
    recent_daily: DailyTokenUsage[];
}

interface WritingStats {
    total_words: number;
    total_chapters_completed: number;
    total_chapters_planned: number;
    target_words: number;
    daily_history: DailyStat[];
    volume_stats: VolumeStat[];
    token_usage?: TokenUsageSummary;
}

/**
 * 统计卡片组件
 */
interface StatCardProps {
    label: string;
    value: string;
    subtext: string;
    icon: React.ElementType;
    color: string;
    delay: number;
}

function StatCard({ label, value, subtext, icon: Icon, color, delay }: StatCardProps) {
    return (
        <motion.div
            initial={{ opacity: 0, y: 20 }}
            animate={{ opacity: 1, y: 0 }}
            transition={{ delay, duration: 0.4, type: 'spring', damping: 20 }}
            className="glass-panel rounded-2xl p-5 relative overflow-hidden group hover:shadow-lg transition-all duration-300"
        >
            <div className={cn("absolute -top-6 -right-6 w-20 h-20 rounded-full blur-2xl opacity-20", color)} />
            <div className="flex items-start justify-between mb-3 relative z-10">
                <div className={cn("p-2.5 rounded-xl transition-colors", color.replace('bg-', 'bg-').replace('/20', '/10'))}>
                    <Icon className={cn("w-5 h-5", color.replace('bg-', 'text-').replace('/20', ''))} />
                </div>
                <span className="text-[10px] text-muted-foreground font-bold uppercase tracking-widest">{label}</span>
            </div>
            <div className="relative z-10 group-hover:translate-x-1 transition-transform duration-300">
                <div className="text-2xl 2xl:text-3xl font-bold text-foreground tracking-tight break-words">{value}</div>
                <div className="text-xs text-muted-foreground mt-1 flex items-center">
                    {subtext}
                </div>
            </div>
        </motion.div>
    );
}

/**
 * 章节进度卡片
 */
function VolumeProgress({ name, completed_chapters, total_chapters, word_count }: VolumeStat) {
    const pct = total_chapters > 0 ? Math.round((completed_chapters / total_chapters) * 100) : 0;

    return (
        <div className="glass-panel rounded-2xl p-5 flex flex-col h-full border border-border/40 hover:border-primary/30 transition-colors">
            <div className="flex items-center justify-between mb-4">
                <div className="flex flex-col">
                    <h4 className="font-bold text-foreground text-sm flex items-center">
                        <BookOpen className="w-3.5 h-3.5 mr-2 text-primary/70" />
                        {name}
                    </h4>
                    <span className="text-[10px] text-muted-foreground mt-0.5">
                        共 {total_chapters} 章节 · {(word_count / 1000).toFixed(1)}k 字
                    </span>
                </div>
                <div className="h-10 w-10 rounded-full bg-primary/5 flex items-center justify-center border border-primary/10">
                    <span className="text-[10px] font-bold text-primary">{pct}%</span>
                </div>
            </div>

            <div className="mt-auto">
                <div className="w-full h-1.5 bg-muted rounded-full overflow-hidden mb-2">
                    <motion.div
                        initial={{ width: 0 }}
                        animate={{ width: `${pct}%` }}
                        transition={{ duration: 0.8, ease: 'easeOut' }}
                        className="h-full bg-gradient-to-r from-primary to-primary/40 rounded-full"
                    />
                </div>
                <div className="flex justify-between text-[10px] font-medium text-muted-foreground">
                    <span>已写 {completed_chapters} 章</span>
                    <span>剩余 {total_chapters - completed_chapters} 章</span>
                </div>
            </div>
        </div>
    );
}

function formatCompactNumber(value: number): string {
    if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(2)}M`;
    if (value >= 10_000) return `${(value / 1000).toFixed(1)}k`;
    return Math.round(value).toLocaleString();
}

/**
 * 写作进度追踪中心
 */
export function WritingProgress() {
    const { projectPath } = useAppStore();
    const [loading, setLoading] = useState(true);
    const [refreshing, setRefreshing] = useState(false);
    const [stats, setStats] = useState<WritingStats | null>(null);

    const fetchData = async () => {
        if (!projectPath) return;
        setRefreshing(true);
        try {
            // 1. 同步今日历史
            await invoke('sync_writing_history', { projectPath });
            // 2. 获取最新统计
            const data = await invoke('get_writing_stats', { projectPath }) as WritingStats;
            setStats(data);
        } catch (error) {
            console.error('Failed to fetch stats:', error);
        } finally {
            setLoading(false);
            setRefreshing(false);
        }
    };

    useEffect(() => {
        fetchData();
    }, [projectPath]);

    // 计算衍生数据
    const derivedData = useMemo(() => {
        if (!stats) return null;

        const totalWords = stats.total_words;
        const targetWords = stats.target_words || 500000;
        const progressPct = ((totalWords / targetWords) * 100).toFixed(1);
        const tokenUsage: TokenUsageSummary = stats.token_usage || {
            request_count: 0,
            total_prompt_tokens: 0,
            total_completion_tokens: 0,
            total_tokens: 0,
            total_cache_read_tokens: 0,
            total_cached_tokens: 0,
            total_cache_miss_tokens: 0,
            total_cache_write_tokens: 0,
            total_reasoning_tokens: 0,
            cache_hit_ratio: 0,
            today_total_tokens: 0,
            today_cache_read_tokens: 0,
            today_cached_tokens: 0,
            today_cache_miss_tokens: 0,
            today_cache_write_tokens: 0,
            recent_daily: [],
        };
        const cacheReadTokens = tokenUsage.total_cache_read_tokens || tokenUsage.total_cached_tokens || 0;
        const cacheWriteTokens = tokenUsage.total_cache_write_tokens || tokenUsage.total_cache_miss_tokens || 0;
        const todayCacheReadTokens = tokenUsage.today_cache_read_tokens || tokenUsage.today_cached_tokens || 0;
        const todayCacheWriteTokens = tokenUsage.today_cache_write_tokens || tokenUsage.today_cache_miss_tokens || 0;

        // 计算今日产出
        let todayOutput = 0;
        if (stats.daily_history.length >= 2) {
            const last = stats.daily_history[stats.daily_history.length - 1];
            const prev = stats.daily_history[stats.daily_history.length - 2];
            todayOutput = last.word_count - prev.word_count;
        } else if (stats.daily_history.length === 1) {
            todayOutput = stats.daily_history[0].word_count;
        }

        // 计算 7 日平均
        const last7 = stats.daily_history.slice(-7);
        let totalRecent = 0;
        if (last7.length >= 2) {
            const diffs = [];
            for (let i = 1; i < last7.length; i++) {
                diffs.push(Math.max(0, last7[i].word_count - last7[i - 1].word_count));
            }
            totalRecent = diffs.reduce((a, b) => a + b, 0) / diffs.length;
        }
        const avg7Day = Math.round(totalRecent);

        // 估算完成时间
        const remaining = Math.max(0, targetWords - totalWords);
        const estDays = avg7Day > 0 ? Math.ceil(remaining / avg7Day) : 0;

        // 准备图表历史数据 (计算每日增量)
        const chartData = stats.daily_history.map((h, i, arr) => {
            const prevCount = i > 0 ? arr[i - 1].word_count : 0;
            const dailyAdded = h.word_count - prevCount;
            return {
                date: h.date.substring(5), // 只取 MM-DD
                total: h.word_count,
                added: Math.max(0, dailyAdded)
            };
        });

        return {
            totalWords,
            targetWords,
            progressPct,
            todayOutput,
            avg7Day,
            estDays,
            tokenUsage,
            cacheReadTokens,
            cacheWriteTokens,
            todayCacheReadTokens,
            todayCacheWriteTokens,
            chartData
        };
    }, [stats]);

    if (loading) {
        return (
            <div className="h-full flex flex-col items-center justify-center opacity-50">
                <Loader2 className="w-10 h-10 text-primary animate-spin mb-4" />
                <p className="text-sm">正在核算手稿字数与创作历史...</p>
            </div>
        );
    }

    if (!stats || !derivedData) {
        return (
            <div className="h-full flex flex-col items-center justify-center">
                <BarChart3 className="w-16 h-16 text-muted-foreground/20 mb-4" />
                <p className="text-muted-foreground">未检测到项目大纲或章节文件</p>
            </div>
        );
    }

    const statCards: StatCardProps[] = [
        {
            label: '当前总字数',
            value: derivedData.totalWords.toLocaleString(),
            subtext: `目标 ${derivedData.targetWords.toLocaleString()} 字`,
            icon: FileText,
            color: 'bg-blue-500/20',
            delay: 0
        },
        {
            label: '已完成章节',
            value: stats.total_chapters_completed.toString(),
            subtext: `共规划 ${stats.total_chapters_planned} 章`,
            icon: BookOpen,
            color: 'bg-emerald-500/20',
            delay: 0.1
        },
        {
            label: '今日产出',
            value: derivedData.todayOutput.toLocaleString(),
            subtext: derivedData.todayOutput > 0 ? `比昨天 +${derivedData.todayOutput}` : '尚未动笔',
            icon: TrendingUp,
            color: 'bg-violet-500/20',
            delay: 0.2
        },
        {
            label: '预计完本',
            value: derivedData.estDays > 0 ? `${derivedData.estDays}天` : '—',
            subtext: derivedData.avg7Day > 0 ? `日均 ${derivedData.avg7Day} 字` : '数据不足',
            icon: Clock,
            color: 'bg-amber-500/20',
            delay: 0.3
        },
        {
            label: '模型 Token',
            value: formatCompactNumber(derivedData.tokenUsage.total_tokens),
            subtext: `今日 ${formatCompactNumber(derivedData.tokenUsage.today_total_tokens)} · ${derivedData.tokenUsage.request_count} 次`,
            icon: Cpu,
            color: 'bg-cyan-500/20',
            delay: 0.4
        },
        {
            label: '缓存读取',
            value: `${Math.round((derivedData.tokenUsage.cache_hit_ratio || 0) * 100)}%`,
            subtext: `今日读取 ${formatCompactNumber(derivedData.todayCacheReadTokens)} · 写入估算 ${formatCompactNumber(derivedData.todayCacheWriteTokens)}`,
            icon: Gauge,
            color: 'bg-rose-500/20',
            delay: 0.5
        },
    ];

    return (
        <div className="h-full overflow-y-auto no-scrollbar pb-10">
            <div className="max-w-6xl mx-auto py-8 px-6 space-y-8">
                {/* 顶部标题与操作 */}
                <div className="flex items-center justify-between">
                    <div className="flex items-center space-x-4">
                        <div className="p-3 bg-primary/10 rounded-2xl border border-primary/20 shadow-sm">
                            <BarChart3 className="w-6 h-6 text-primary" />
                        </div>
                        <div>
                            <h2 className="text-2xl font-black tracking-tight flex items-center">
                                写作进度追踪
                                {refreshing && <Loader2 className="w-4 h-4 ml-2 animate-spin text-muted-foreground" />}
                            </h2>
                            <p className="text-sm text-muted-foreground font-medium">驱动创作的每一份数据都清晰可见</p>
                        </div>
                    </div>

                    <button
                        onClick={fetchData}
                        disabled={refreshing}
                        className="p-2 hover:bg-muted rounded-lg transition-colors text-muted-foreground hover:text-foreground"
                        title="刷新数据"
                    >
                        <RefreshCw className={cn("w-5 h-5", refreshing && "animate-spin")} />
                    </button>
                </div>

                {/* 统计卡片网格 */}
                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-6 gap-4">
                    {statCards.map((s, idx) => (
                        <StatCard key={idx} {...s} />
                    ))}
                </div>

                <div className="grid grid-cols-1 lg:grid-cols-3 gap-6">
                    {/* 左侧：可视化图表 (2/3 宽度) */}
                    <div className="lg:col-span-2 space-y-6">
                        {/* 历史增长趋势 */}
                        <div className="glass-panel rounded-3xl p-6 border border-border/40">
                            <div className="flex items-center justify-between mb-6">
                                <h3 className="font-bold flex items-center text-sm">
                                    <Sparkles className="w-4 h-4 mr-2 text-primary" />
                                    创作增长趋势 (近30次记录)
                                </h3>
                                <div className="flex items-center space-x-2 text-[10px] font-bold text-muted-foreground bg-muted hover:bg-muted/80 px-2 py-1 rounded-md transition-colors cursor-default">
                                    <Activity className="w-3 h-3" />
                                    <span>HISTORY LOG</span>
                                </div>
                            </div>

                            <div className="h-64 w-full">
                                <ResponsiveContainer width="100%" height="100%">
                                    <AreaChart data={derivedData.chartData} margin={{ top: 10, right: 10, left: -20, bottom: 0 }}>
                                        <defs>
                                            <linearGradient id="colorTotal" x1="0" y1="0" x2="0" y2="1">
                                                <stop offset="5%" stopColor="#3b82f6" stopOpacity={0.3} />
                                                <stop offset="95%" stopColor="#3b82f6" stopOpacity={0} />
                                            </linearGradient>
                                        </defs>
                                        <CartesianGrid strokeDasharray="3 3" vertical={false} stroke="rgba(255,255,255,0.05)" />
                                        <XAxis
                                            dataKey="date"
                                            axisLine={false}
                                            tickLine={false}
                                            tick={{ fontSize: 10, fill: 'hsl(var(--muted-foreground))' }}
                                        />
                                        <YAxis
                                            axisLine={false}
                                            tickLine={false}
                                            tick={{ fontSize: 10, fill: 'hsl(var(--muted-foreground))' }}
                                        />
                                        <Tooltip
                                            contentStyle={{
                                                backgroundColor: 'hsl(var(--background))',
                                                border: 'none',
                                                borderRadius: '12px',
                                                fontSize: '12px',
                                                color: '#fff'
                                            }}
                                            itemStyle={{ color: '#fff' }}
                                        />
                                        <Area
                                            type="monotone"
                                            dataKey="total"
                                            name="累计字数"
                                            stroke="#3b82f6"
                                            strokeWidth={3}
                                            fillOpacity={1}
                                            fill="url(#colorTotal)"
                                            animationDuration={1500}
                                        />
                                    </AreaChart>
                                </ResponsiveContainer>
                            </div>
                        </div>

                        {/* 每日产出分布 */}
                        <div className="glass-panel rounded-3xl p-6 border border-border/40">
                            <h3 className="font-bold text-sm mb-6">每日写作增量</h3>
                            <div className="h-48 w-full">
                                <ResponsiveContainer width="100%" height="100%">
                                    <BarChart data={derivedData.chartData}>
                                        <XAxis
                                            dataKey="date"
                                            axisLine={false}
                                            tickLine={false}
                                            tick={{ fontSize: 10, fill: 'hsl(var(--muted-foreground))' }}
                                        />
                                        <Tooltip
                                            cursor={{ fill: 'hsl(var(--muted) / 0.1)' }}
                                            contentStyle={{
                                                backgroundColor: 'hsl(var(--background))',
                                                border: 'none',
                                                borderRadius: '12px',
                                                fontSize: '11px'
                                            }}
                                        />
                                        <Bar dataKey="added" name="新增字数" radius={[4, 4, 0, 0]}>
                                            {derivedData.chartData.map((_entry, index) => (
                                                <Cell
                                                    key={`cell-${index}`}
                                                    fill={index === derivedData.chartData.length - 1 ? '#3b82f6' : '#3b82f64d'}
                                                />
                                            ))}
                                        </Bar>
                                    </BarChart>
                                </ResponsiveContainer>
                            </div>
                        </div>
                    </div>

                    {/* 右侧：全书进度与卷进度 (1/3 宽度) */}
                    <div className="space-y-6">
                        {/* 核心总进度 */}
                        <div className="glass-panel rounded-3xl p-6 border border-border/40 bg-primary/5">
                            <div className="flex items-center justify-between mb-2">
                                <span className="text-xs font-bold text-primary tracking-widest uppercase">Overall Progress</span>
                                <div className="px-2 py-0.5 rounded-full bg-primary/20 text-primary text-[10px] font-black border border-primary/20">
                                    {derivedData.progressPct}%
                                </div>
                            </div>
                            <div className="text-4xl font-black text-foreground mb-4">
                                {derivedData.progressPct}<span className="text-lg opacity-50 ml-1">%</span>
                            </div>

                            <div className="w-full h-3 bg-muted rounded-full overflow-hidden mb-4">
                                <motion.div
                                    initial={{ width: 0 }}
                                    animate={{ width: `${derivedData.progressPct}%` }}
                                    transition={{ duration: 1.2, ease: 'easeOut' }}
                                    className="h-full bg-gradient-to-r from-primary via-primary/80 to-primary/40 rounded-full shadow-lg shadow-primary/20"
                                />
                            </div>

                            <div className="space-y-2">
                                <div className="flex justify-between text-[11px] text-muted-foreground">
                                    <span>未完成字数</span>
                                    <span className="font-bold text-foreground">{(Math.max(0, derivedData.targetWords - derivedData.totalWords)).toLocaleString()}</span>
                                </div>
                                <div className="flex justify-between text-[11px] text-muted-foreground">
                                    <span>章节完成度</span>
                                    <span className="font-bold text-foreground">{stats.total_chapters_completed} / {stats.total_chapters_planned}</span>
                                </div>
                            </div>
                        </div>

                        <div className="glass-panel rounded-3xl p-6 border border-border/40">
                            <div className="flex items-center justify-between mb-4">
                                <h3 className="font-bold text-sm flex items-center">
                                    <Cpu className="w-4 h-4 mr-2 text-cyan-500" />
                                    模型消耗
                                </h3>
                                <span className="text-[10px] font-bold text-muted-foreground uppercase tracking-widest">
                                    Token
                                </span>
                            </div>
                            <div className="space-y-3 text-xs">
                                <div className="flex justify-between text-muted-foreground">
                                    <span>输入 Token</span>
                                    <span className="font-bold text-foreground">{derivedData.tokenUsage.total_prompt_tokens.toLocaleString()}</span>
                                </div>
                                <div className="flex justify-between text-muted-foreground">
                                    <span>输出 Token</span>
                                    <span className="font-bold text-foreground">{derivedData.tokenUsage.total_completion_tokens.toLocaleString()}</span>
                                </div>
                                <div className="flex justify-between text-muted-foreground">
                                    <span>缓存读取/命中</span>
                                    <span className="font-bold text-foreground">{derivedData.cacheReadTokens.toLocaleString()}</span>
                                </div>
                                <div className="flex justify-between text-muted-foreground">
                                    <span>未命中/写入估算</span>
                                    <span className="font-bold text-foreground">{derivedData.cacheWriteTokens.toLocaleString()}</span>
                                </div>
                                <div className="flex justify-between text-muted-foreground">
                                    <span>推理 Token</span>
                                    <span className="font-bold text-foreground">{derivedData.tokenUsage.total_reasoning_tokens.toLocaleString()}</span>
                                </div>
                                <div className="rounded-xl border border-border/50 bg-muted/20 px-3 py-2 leading-relaxed text-muted-foreground">
                                    OpenAI 的 cached_tokens 和 DeepSeek 的 prompt_cache_hit_tokens 表示缓存读取；未命中量用于估算本次新处理或可能写入缓存的输入。
                                </div>
                            </div>
                        </div>

                        {/* 各卷分项进度 */}
                        <div className="space-y-4">
                            <h3 className="font-bold text-sm px-2 flex items-center">
                                <Activity className="w-4 h-4 mr-2" />
                                卷级进度分布
                            </h3>
                            <div className="grid grid-cols-1 gap-4">
                                {stats.volume_stats.map((vol, idx) => (
                                    <VolumeProgress key={idx} {...vol} />
                                ))}
                            </div>
                        </div>
                    </div>
                </div>
            </div>
        </div>
    );
}
