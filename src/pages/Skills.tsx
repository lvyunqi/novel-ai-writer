import { useState, useEffect, useCallback, useRef } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import {
    Brain, Plus, Search, Trash2, Upload, Play, Square, ChevronLeft,
    ChevronRight, BookOpen, FileText, Loader2,
    RefreshCw, Check, AlertCircle
} from 'lucide-react';
import { listen } from '@tauri-apps/api/event';
import { open } from '@tauri-apps/plugin-dialog';
import { useAppStore } from '../store';
import { showToast } from '../components/ui/ToastContainer';
import { appConfirm } from '../components/ui/AppDialog';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';
import { isMobilePlatform } from '../lib/platform';
import { cn } from '../lib/utils';
import {
    listSkills, getSkill, createSkill, deleteSkill,
    importNovelToSkill, importNovelTextToSkill, startSkillAnalysis, getAnalysisProgress, cancelSkillAnalysis,
    previewSkillAnalysisArtifact,
    listSkillKBEntries, deleteSkillKBEntry, previewNovelChapters, previewNovelTextChapters, queryModelContext,
    listSkillIndexes, querySkillIndex,
    type SkillMeta, type SkillKBEntry, type AnalysisProgress, type ImportResult,
    type ModelContextInfo, type AnalysisMode, type ChapterBoundaryTable, type SkillIndex,
    type AnalysisStageStatus, type AnalysisArtifactPreview
} from '../lib/api';

// Dimension metadata
const DIMENSIONS = [
    { id: 'narrative_voice', name: '叙事语气', color: 'text-blue-400' },
    { id: 'character_description', name: '角色刻画', color: 'text-pink-400' },
    { id: 'dialogue_style', name: '对话风格', color: 'text-green-400' },
    { id: 'scene_setting', name: '场景构建', color: 'text-emerald-400' },
    { id: 'pacing_rhythm', name: '节奏把控', color: 'text-yellow-400' },
    { id: 'emotional_rendering', name: '情感渲染', color: 'text-rose-400' },
    { id: 'action_combat', name: '动作/战斗', color: 'text-orange-400' },
    { id: 'foreshadowing', name: '伏笔技巧', color: 'text-purple-400' },
    { id: 'transition_technique', name: '转场手法', color: 'text-cyan-400' },
    { id: 'thematic_expression', name: '主题表达', color: 'text-indigo-400' },
];

const dimNameMap: Record<string, string> = {};
DIMENSIONS.forEach(d => { dimNameMap[d.id] = d.name; });

const analysisModeLabel: Record<AnalysisMode, string> = {
    coherent_serial: '连贯读文',
    fast_parallel: '快速并行',
};

const SKILL_LONG_CONTEXT_HINT_TOKENS = 1_000_000;
const SKILL_DEFAULT_CONTEXT_TOKENS = 128_000;
const SKILL_MIN_INPUT_BUDGET_TOKENS = 8_000;
const SKILL_PROMPT_BASE_RESERVED_TOKENS = 24_000;
const SKILL_PROMPT_PER_DIMENSION_TOKENS = 2_000;
const SKILL_MIN_SAFETY_MARGIN_TOKENS = 16_000;
const SKILL_SAFETY_MARGIN_RATIO = 0.2;
const SKILL_AUTO_MAX_CHAPTERS_PER_BATCH = 10_000;

const indexTypeLabel: Record<string, string> = {
    scene: '场景',
    emotion: '情绪',
    narrative_function: '叙事',
    character_relationship: '关系',
    custom: '自定义',
};

type SkillView = 'list' | 'detail' | 'import' | 'analysis';

export function Skills() {
    const { llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmMaxTokens, llmLongContextEnabled } = useAppStore();
    const isMobile = isMobilePlatform();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const effectiveModel = llmModel || fallbackModel;

    const [view, setView] = useState<SkillView>('list');
    const [skills, setSkills] = useState<SkillMeta[]>([]);
    const [selectedSkillId, setSelectedSkillId] = useState<string | null>(null);
    const [selectedSkill, setSelectedSkill] = useState<SkillMeta | null>(null);
    const [loading, setLoading] = useState(false);
    const [searchQuery, setSearchQuery] = useState('');

    // KB browsing state
    const [kbEntries, setKbEntries] = useState<SkillKBEntry[]>([]);
    const [skillIndexes, setSkillIndexes] = useState<SkillIndex[]>([]);
    const [indexedEntries, setIndexedEntries] = useState<SkillKBEntry[] | null>(null);
    const [selectedIndexId, setSelectedIndexId] = useState<string | null>(null);
    const [kbCategory, setKbCategory] = useState<string | null>(null);
    const [expandedEntryId, setExpandedEntryId] = useState<string | null>(null);

    // Import wizard state
    const [importStep, setImportStep] = useState(0);
    const [importFilePath, setImportFilePath] = useState('');
    const [importDisplayName, setImportDisplayName] = useState('');
    const [importTextContent, setImportTextContent] = useState('');
    const [importTitle, setImportTitle] = useState('');
    const [importAuthor, setImportAuthor] = useState('');
    const [importPattern, setImportPattern] = useState('');
    const [importResult, setImportResult] = useState<ImportResult | null>(null);
    const [importAnalysisMode, setImportAnalysisMode] = useState<AnalysisMode>('coherent_serial');
    const [importBatchSize, setImportBatchSize] = useState(15);
    const [importWorkers, setImportWorkers] = useState(1);
    const [importDimensions, setImportDimensions] = useState<string[]>(DIMENSIONS.map(d => d.id));
    const [importing, setImporting] = useState(false);
    const [previewData, setPreviewData] = useState<Record<string, unknown> | null>(null);
    const [previewing, setPreviewing] = useState(false);

    // Model context info (from models.dev)
    const [modelContext, setModelContext] = useState<ModelContextInfo | null>(null);
    const [modelContextLoading, setModelContextLoading] = useState(false);

    // Analysis state
    const [analysisProgress, setAnalysisProgress] = useState<AnalysisProgress | null>(null);
    const [activeAnalysisNovelId, setActiveAnalysisNovelId] = useState<string | null>(null);
    const [selectedArtifactStageId, setSelectedArtifactStageId] = useState<string | null>(null);
    const [artifactPreview, setArtifactPreview] = useState<AnalysisArtifactPreview | null>(null);
    const [artifactLoading, setArtifactLoading] = useState(false);
    const [artifactError, setArtifactError] = useState<string | null>(null);
    const progressTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
    const importFileInputRef = useRef<HTMLInputElement | null>(null);
    const modelContextKeyRef = useRef('');

    // Create dialog
    const [showCreateDialog, setShowCreateDialog] = useState(false);
    const [newName, setNewName] = useState('');
    const [newDesc, setNewDesc] = useState('');
    const [newTags, setNewTags] = useState('');

    // Load skills list
    const loadSkills = useCallback(async () => {
        setLoading(true);
        const result = await listSkills();
        setSkills(result);
        setLoading(false);
    }, []);

    useEffect(() => { loadSkills(); }, [loadSkills]);

    // Load skill details
    const loadSkillDetail = useCallback(async (skillId: string) => {
        const skill = await getSkill(skillId);
        if (skill) {
            setSelectedSkill(skill);
            setSelectedSkillId(skillId);
            const [entries, indexes] = await Promise.all([
                listSkillKBEntries(skillId),
                listSkillIndexes(skillId),
            ]);
            setKbEntries(entries);
            setSkillIndexes(indexes);
            setIndexedEntries(null);
            setSelectedIndexId(null);
        }
    }, []);

    // Listen to analysis progress events
    useEffect(() => {
        let unlisten: (() => void) | null = null;
        (async () => {
            unlisten = await listen<string>('skill-analysis-progress', (event) => {
                try {
                    const progress = JSON.parse(event.payload) as AnalysisProgress;
                    setAnalysisProgress(progress);
                } catch { /* ignore */ }
            });
        })();
        return () => { if (unlisten) unlisten(); };
    }, []);

    // Listen to analysis done event
    useEffect(() => {
        let unlisten: (() => void) | null = null;
        (async () => {
            unlisten = await listen<string>('skill-analysis-done', () => {
                showToast('分析完成！', 'success');
                if (selectedSkillId) loadSkillDetail(selectedSkillId);
                loadSkills();
            });
        })();
        return () => { if (unlisten) unlisten(); };
    }, [selectedSkillId, loadSkillDetail, loadSkills]);

    // Handle create
    const handleCreate = async () => {
        if (!newName.trim()) return;
        const tags = newTags.split(/[,，]/).map(t => t.trim()).filter(Boolean);
        const skill = await createSkill(newName.trim(), newDesc.trim(), tags);
        if (skill) {
            showToast('技能创建成功', 'success');
            setShowCreateDialog(false);
            setNewName(''); setNewDesc(''); setNewTags('');
            await loadSkills();
            setSelectedSkillId(skill.id);
            setSelectedSkill(skill);
            setView('detail');
        }
    };

    // Handle delete
    const handleDelete = async (skillId: string) => {
        const confirmed = await appConfirm({
            title: '删除技能',
            message: '确定要删除这个技能吗？所有分析数据和索引都会丢失。',
            variant: 'warning',
            confirmText: '删除',
        });
        if (!confirmed) return;
        const result = await deleteSkill(skillId);
        if (result.success) {
            showToast('技能已删除', 'success');
            setView('list');
            setSelectedSkillId(null);
            setSelectedSkill(null);
            loadSkills();
        }
    };

    const stripTxtExtension = (name: string) => name.replace(/\.txt$/i, '');

    const displayNameFromPath = (path: string) => {
        const raw = path.split(/[/?#]/).pop()?.split(/[/\\]/).pop() || path;
        try {
            return decodeURIComponent(raw);
        } catch {
            return raw;
        }
    };

    const decodeTextFile = async (file: File) => {
        const buffer = await file.arrayBuffer();
        const encodings = ['utf-8', 'gb18030', 'gbk'];
        for (const encoding of encodings) {
            try {
                return new TextDecoder(encoding, { fatal: encoding === 'utf-8' }).decode(buffer);
            } catch {
                // Try next encoding.
            }
        }
        return new TextDecoder().decode(buffer);
    };

    const handleMobileFileInput = async (event: React.ChangeEvent<HTMLInputElement>) => {
        const file = event.target.files?.[0];
        event.target.value = '';
        if (!file) return;
        if (!file.name.toLowerCase().endsWith('.txt')) {
            showToast('请选择 .txt 文本文件', 'warning');
            return;
        }
        try {
            const content = await decodeTextFile(file);
            setImportFilePath(file.name);
            setImportDisplayName(file.name);
            setImportTextContent(content);
            setPreviewData(null);
            setImportStep(0);
            if (!importTitle) setImportTitle(stripTxtExtension(file.name));
            showToast(`已选择《${stripTxtExtension(file.name)}》`, 'success');
        } catch (err) {
            showToast(`读取文件失败：${String(err)}`, 'error');
        }
    };

    // Handle import file selection
    const handleSelectFile = async () => {
        if (isMobile) {
            importFileInputRef.current?.click();
            return;
        }
        const path = await open({
            filters: [{ name: '文本文件', extensions: ['txt'] }],
            multiple: false,
        });
        if (path && typeof path === 'string') {
            setImportFilePath(path);
            setImportDisplayName(displayNameFromPath(path));
            setImportTextContent('');
            setPreviewData(null);
            // Try to extract title from filename
            const fname = stripTxtExtension(displayNameFromPath(path));
            if (!importTitle) setImportTitle(fname);
        }
    };

    // Handle import
    const handleImport = async () => {
        if (!selectedSkillId || !importFilePath) return;
        setImporting(true);
        const result = importTextContent
            ? await importNovelTextToSkill(
                selectedSkillId, importDisplayName || importFilePath, importTextContent,
                importTitle, importAuthor, importPattern || undefined
            )
            : await importNovelToSkill(
                selectedSkillId, importFilePath, importTitle, importAuthor, importPattern || undefined
            );
        setImporting(false);
        if (result.success) {
            setImportResult(result);
            setImportStep(2);
            showToast(`导入成功！共 ${result.total_chapters} 章`, 'success');
            loadSkillDetail(selectedSkillId);
        } else {
            showToast(`导入失败: ${result.error}`, 'error');
        }
    };

    // Handle start analysis
    const handleStartAnalysis = async () => {
        if (!selectedSkillId || !importResult) return;
        if (!fallbackEndpoint || !llmApiKey || !effectiveModel) {
            showToast('请先在设置中配置LLM API', 'error');
            return;
        }
        const result = await startSkillAnalysis(
            selectedSkillId, importResult.novel_id,
            fallbackEndpoint, llmApiKey, effectiveModel,
            importAnalysisMode === 'coherent_serial' ? undefined : importBatchSize,
            importAnalysisMode === 'coherent_serial' ? 1 : importWorkers,
            importDimensions,
            importAnalysisMode,
            llmLongContextEnabled ? SKILL_LONG_CONTEXT_HINT_TOKENS : modelContext?.context,
            llmProxyEnabled,
            llmProxyUrl,
            normalizeMaxTokens(llmMaxTokens),
            llmLongContextEnabled
        );
        if (result.success) {
            setActiveAnalysisNovelId(importResult.novel_id);
            setSelectedArtifactStageId(null);
            setArtifactPreview(null);
            setArtifactError(null);
            setView('analysis');
            showToast('分析已启动', 'success');
        } else {
            showToast(`启动失败: ${result.error}`, 'error');
        }
    };

    // Handle cancel analysis
    const handleCancelAnalysis = async () => {
        if (!selectedSkillId) return;
        await cancelSkillAnalysis(selectedSkillId);
        showToast('正在取消分析...', 'info');
    };

    // Handle reanalyze from detail view
    const handleReanalyze = async (novelId: string) => {
        if (!selectedSkillId || !fallbackEndpoint || !llmApiKey || !effectiveModel) {
            showToast('请先在设置中配置LLM API', 'error');
            return;
        }
        const result = await startSkillAnalysis(
            selectedSkillId, novelId,
            fallbackEndpoint, llmApiKey, effectiveModel,
            undefined, undefined, undefined, undefined,
            llmLongContextEnabled ? SKILL_LONG_CONTEXT_HINT_TOKENS : modelContext?.context,
            llmProxyEnabled,
            llmProxyUrl,
            normalizeMaxTokens(llmMaxTokens),
            llmLongContextEnabled
        );
        if (result.success) {
            setActiveAnalysisNovelId(novelId);
            setSelectedArtifactStageId(null);
            setArtifactPreview(null);
            setArtifactError(null);
            setView('analysis');
            showToast('重新分析已启动', 'success');
        }
    };

    const handleResumeAnalysis = async () => {
        const novelId = activeAnalysisNovelId || selectedSkill?.source_novels[0]?.id;
        if (!novelId) {
            showToast('没有可继续的来源小说', 'error');
            return;
        }
        await handleReanalyze(novelId);
    };

    const handlePreviewArtifact = async (stage: AnalysisStageStatus) => {
        if (!selectedSkillId || !stage.artifact_path) return;
        setSelectedArtifactStageId(stage.id);
        setArtifactLoading(true);
        setArtifactError(null);
        const preview = await previewSkillAnalysisArtifact(selectedSkillId, stage.artifact_path);
        setArtifactLoading(false);
        if (preview) {
            setArtifactPreview(preview);
        } else {
            setArtifactPreview(null);
            setArtifactError('阶段产物暂不可读，可能尚未生成或已被清理。');
        }
    };

    const summarizeArtifactPreview = (preview: AnalysisArtifactPreview) => {
        if (preview.kind === 'directory') {
            return `目录产物，包含 ${preview.files.length} 个可见文件。`;
        }
        const content = preview.content || '';
        const lines = content.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
        return lines.slice(0, 6).join('\n') || '文件已生成，但暂未提取到可读摘要。';
    };

    // Poll progress when in analysis view
    useEffect(() => {
        if (view === 'analysis' && selectedSkillId) {
            const poll = async () => {
                const p = await getAnalysisProgress(selectedSkillId);
                setAnalysisProgress(p);
                if (p.phase === 'done' || p.phase === 'error' || p.phase === 'cancelled') {
                    if (progressTimerRef.current) {
                        clearInterval(progressTimerRef.current);
                        progressTimerRef.current = null;
                    }
                }
            };
            poll();
            progressTimerRef.current = setInterval(poll, 3000);
            return () => {
                if (progressTimerRef.current) {
                    clearInterval(progressTimerRef.current);
                    progressTimerRef.current = null;
                }
            };
        }
    }, [view, selectedSkillId]);

    // Auto-query model context when entering analysis config step
    useEffect(() => {
        if (importStep !== 2 || !effectiveModel) return;
        const queryKey = `${effectiveModel}|${llmProxyEnabled ? '1' : '0'}|${llmProxyUrl || ''}`;
        if (modelContextKeyRef.current === queryKey) return;

        modelContextKeyRef.current = queryKey;
        setModelContext(null);
        setModelContextLoading(true);
        let cancelled = false;
        queryModelContext(effectiveModel, llmProxyEnabled, llmProxyUrl).then(info => {
            if (!cancelled) {
                setModelContext(info);
                setModelContextLoading(false);
            }
        }).catch(() => {
            if (!cancelled) {
                setModelContextLoading(false);
            }
        });
        return () => {
            cancelled = true;
        }
    }, [importStep, effectiveModel, llmProxyEnabled, llmProxyUrl]);

    const getEffectiveContextTokens = () => {
        const detected = modelContext?.context || SKILL_DEFAULT_CONTEXT_TOKENS;
        return llmLongContextEnabled
            ? Math.max(detected, SKILL_LONG_CONTEXT_HINT_TOKENS)
            : Math.max(detected, SKILL_MIN_INPUT_BUDGET_TOKENS * 4);
    };

    const getSkillInputBudgetTokens = () => {
        const contextTokens = getEffectiveContextTokens();
        let promptReserved = SKILL_PROMPT_BASE_RESERVED_TOKENS + importDimensions.length * SKILL_PROMPT_PER_DIMENSION_TOKENS;
        let safetyMargin = Math.max(SKILL_MIN_SAFETY_MARGIN_TOKENS, Math.ceil(contextTokens * SKILL_SAFETY_MARGIN_RATIO));
        if (promptReserved + safetyMargin + SKILL_MIN_INPUT_BUDGET_TOKENS >= contextTokens) {
            safetyMargin = Math.max(4000, Math.floor(contextTokens / 10));
            promptReserved = Math.max(
                4000,
                contextTokens - safetyMargin - SKILL_MIN_INPUT_BUDGET_TOKENS - 4000
            );
        }
        const outputTokens = Math.min(
            normalizeMaxTokens(llmMaxTokens),
            Math.max(1, contextTokens - promptReserved - safetyMargin - SKILL_MIN_INPUT_BUDGET_TOKENS)
        );
        const availableInputTokens = Math.max(
            SKILL_MIN_INPUT_BUDGET_TOKENS,
            contextTokens - outputTokens - promptReserved - safetyMargin
        );
        return { contextTokens, outputTokens, promptReserved, safetyMargin, availableInputTokens };
    };

    // Helper: calculate batch char budget from conservative token budget
    const calcBatchCharBudget = () => {
        const { availableInputTokens } = getSkillInputBudgetTokens();
        return Math.floor(availableInputTokens / 1.6);
    };

    // Helper: estimate batch count based on model context
    const estimateBatchCount = () => {
        if (!importResult) return 0;
        const effectiveBatchSize = importAnalysisMode === 'coherent_serial'
            ? SKILL_AUTO_MAX_CHAPTERS_PER_BATCH
            : importBatchSize;
        if (!previewData) return Math.ceil(importResult.total_chapters / effectiveBatchSize);
        const totalChars = (previewData as Record<string, unknown>).total_chars as number || 0;
        const avgCharsPerChapter = importResult.total_chapters > 0 ? totalChars / importResult.total_chapters : 3000;
        const budget = calcBatchCharBudget();
        // Estimate how many chapters fit per batch
        const chaptersPerBatch = Math.max(1, Math.min(effectiveBatchSize, Math.floor(budget / avgCharsPerChapter)));
        return Math.ceil(importResult.total_chapters / chaptersPerBatch);
    };

    // Filter skills by search
    const filteredSkills = skills.filter(s =>
        !searchQuery || s.name.toLowerCase().includes(searchQuery.toLowerCase())
        || s.tags.some(t => t.toLowerCase().includes(searchQuery.toLowerCase()))
    );

    // Status badge
    const StatusBadge = ({ status }: { status: string }) => {
        const config: Record<string, { color: string; label: string }> = {
            draft: { color: 'bg-gray-500/20 text-gray-400', label: '草稿' },
            analyzing: { color: 'bg-yellow-500/20 text-yellow-400', label: '分析中' },
            ready: { color: 'bg-green-500/20 text-green-400', label: '就绪' },
            error: { color: 'bg-red-500/20 text-red-400', label: '错误' },
        };
        const c = config[status] || config.draft;
        return <span className={`px-2 py-0.5 rounded-full text-xs font-medium ${c.color}`}>{c.label}</span>;
    };

    // ===================== VIEWS =====================

    // === List View ===
    const renderListView = () => (
        <div className="h-full flex flex-col">
            {/* Header */}
            <div className={cn("flex gap-4", isMobile ? "flex-col p-3 pb-3" : "items-center justify-between p-6 pb-4")}>
                <div>
                    <h1 className={cn("font-bold", isMobile ? "text-xl" : "text-2xl")}>写作技能</h1>
                    <p className="text-sm text-muted-foreground mt-1">导入优秀小说 → AI分析写作风格 → 生成可复用的写作技巧</p>
                </div>
                <button
                    onClick={() => setShowCreateDialog(true)}
                    className={cn(
                        "flex items-center justify-center gap-2 px-4 py-2 bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors",
                        isMobile && "w-full"
                    )}
                >
                    <Plus className="w-4 h-4" /> 创建技能
                </button>
            </div>

            {/* Search */}
            <div className={cn(isMobile ? "px-3 pb-3" : "px-6 pb-4")}>
                <div className="relative">
                    <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-muted-foreground" />
                    <input
                        type="text"
                        value={searchQuery}
                        onChange={e => setSearchQuery(e.target.value)}
                        placeholder="搜索技能..."
                        className="w-full pl-10 pr-4 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                    />
                </div>
            </div>

            {/* Grid */}
            <div className={cn("flex-1 overflow-y-auto", isMobile ? "px-3 pb-3" : "px-6 pb-6")}>
                {loading ? (
                    <div className="flex items-center justify-center h-40">
                        <Loader2 className="w-6 h-6 animate-spin text-muted-foreground" />
                    </div>
                ) : filteredSkills.length === 0 ? (
                    <div className="flex flex-col items-center justify-center h-40 text-muted-foreground">
                        <Brain className="w-12 h-12 mb-3 opacity-30" />
                        <p>暂无技能，点击"创建技能"开始</p>
                    </div>
                ) : (
                    <div className={cn("grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3", isMobile ? "gap-3" : "gap-4")}>
                        {filteredSkills.map(skill => (
                            <motion.div
                                key={skill.id}
                                initial={{ opacity: 0, y: 10 }}
                                animate={{ opacity: 1, y: 0 }}
                                className={cn(
                                    "glass-panel border border-border/50 rounded-xl cursor-pointer hover:border-primary/30 transition-all group",
                                    isMobile ? "p-4" : "p-5"
                                )}
                                onClick={() => {
                                    loadSkillDetail(skill.id);
                                    setView('detail');
                                }}
                            >
                                <div className="flex items-start justify-between mb-3">
                                    <div className="flex items-center gap-2">
                                        <Brain className="w-5 h-5 text-primary" />
                                        <h3 className="font-semibold truncate">{skill.name}</h3>
                                    </div>
                                    <StatusBadge status={skill.status} />
                                </div>
                                <p className="text-sm text-muted-foreground line-clamp-2 mb-3">{skill.description || '暂无描述'}</p>
                                <div className="flex items-center gap-3 text-xs text-muted-foreground">
                                    <span className="flex items-center gap-1">
                                        <BookOpen className="w-3 h-3" />
                                        {skill.source_novels.length} 部小说
                                    </span>
                                    <span className="flex items-center gap-1">
                                        <FileText className="w-3 h-3" />
                                        {skill.dimensions.length} 维度
                                    </span>
                                </div>
                                {skill.tags.length > 0 && (
                                    <div className="flex flex-wrap gap-1 mt-3">
                                        {skill.tags.slice(0, 3).map(tag => (
                                            <span key={tag} className="px-2 py-0.5 bg-primary/10 text-primary rounded text-xs">{tag}</span>
                                        ))}
                                    </div>
                                )}
                                {/* Mini capability bars */}
                                {Object.keys(skill.capability_scores).length > 0 && (
                                    <div className="mt-3 flex gap-0.5">
                                        {DIMENSIONS.map(dim => {
                                            const score = skill.capability_scores[dim.id] || 0;
                                            return (
                                                <div key={dim.id} className="flex-1 h-1.5 bg-muted/30 rounded-full overflow-hidden" title={`${dim.name}: ${Math.round(score * 100)}%`}>
                                                    <div className="h-full bg-primary/60 rounded-full" style={{ width: `${score * 100}%` }} />
                                                </div>
                                            );
                                        })}
                                    </div>
                                )}
                            </motion.div>
                        ))}
                    </div>
                )}
            </div>

            {/* Create Dialog */}
            <AnimatePresence>
                {showCreateDialog && (
                    <motion.div
                        initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}
                        className={cn(
                            "fixed inset-0 bg-black/50 flex z-50",
                            isMobile ? "items-end justify-center p-3 pb-[calc(0.75rem+env(safe-area-inset-bottom))]" : "items-center justify-center"
                        )}
                        onClick={() => setShowCreateDialog(false)}
                    >
                        <motion.div
                            initial={{ scale: 0.95, opacity: 0 }} animate={{ scale: 1, opacity: 1 }} exit={{ scale: 0.95, opacity: 0 }}
                            className={cn(
                                "glass-panel border border-border/50 rounded-2xl w-full max-w-md",
                                isMobile ? "p-4 max-h-[88vh] overflow-y-auto" : "p-6"
                            )}
                            onClick={e => e.stopPropagation()}
                        >
                            <h2 className="text-lg font-semibold mb-4">创建新技能</h2>
                            <div className="space-y-4">
                                <div>
                                    <label className="text-sm text-muted-foreground mb-1 block">名称 *</label>
                                    <input
                                        type="text" value={newName} onChange={e => setNewName(e.target.value)}
                                        placeholder="如：金庸武侠风格"
                                        className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                                    />
                                </div>
                                <div>
                                    <label className="text-sm text-muted-foreground mb-1 block">描述</label>
                                    <textarea
                                        value={newDesc} onChange={e => setNewDesc(e.target.value)}
                                        placeholder="描述这个技能的目标风格..."
                                        rows={3}
                                        className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
                                    />
                                </div>
                                <div>
                                    <label className="text-sm text-muted-foreground mb-1 block">标签（逗号分隔）</label>
                                    <input
                                        type="text" value={newTags} onChange={e => setNewTags(e.target.value)}
                                        placeholder="武侠, 古风, 动作"
                                        className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                                    />
                                </div>
                            </div>
                            <div className={cn("flex gap-3 mt-6", isMobile ? "justify-stretch" : "justify-end")}>
                                <button onClick={() => setShowCreateDialog(false)} className={cn("px-4 py-2 text-sm text-muted-foreground hover:text-foreground transition-colors", isMobile && "flex-1")}>取消</button>
                                <button onClick={handleCreate} disabled={!newName.trim()} className={cn("px-4 py-2 bg-primary text-primary-foreground rounded-lg text-sm hover:bg-primary/90 transition-colors disabled:opacity-50", isMobile && "flex-1")}>创建</button>
                            </div>
                        </motion.div>
                    </motion.div>
                )}
            </AnimatePresence>
        </div>
    );

    // === Detail View ===
    const renderDetailView = () => {
        if (!selectedSkill) return null;
        const visibleEntries = indexedEntries ?? kbEntries;
        const filteredEntries = kbCategory
            ? visibleEntries.filter(e => e.category === kbCategory)
            : visibleEntries;
        const selectedIndex = skillIndexes.find(index => index.id === selectedIndexId);
        const generatedIndexes = skillIndexes.filter(index => index.generated);

        return (
            <div className="h-full flex flex-col">
                {/* Header */}
                <div className={cn("flex gap-3 border-b border-border/30", isMobile ? "flex-wrap items-start p-3 pb-3" : "items-center p-6 pb-4")}>
                    <button
                        onClick={() => { setView('list'); setSelectedSkillId(null); setSelectedSkill(null); }}
                        className="p-1.5 hover:bg-muted/50 rounded-lg transition-colors"
                    >
                        <ChevronLeft className="w-5 h-5" />
                    </button>
                    <div className="flex-1 min-w-0">
                        <div className={cn("flex gap-3", isMobile ? "items-start flex-wrap" : "items-center")}>
                            <h1 className="text-xl font-bold truncate">{selectedSkill.name}</h1>
                            <StatusBadge status={selectedSkill.status} />
                        </div>
                        <p className="text-sm text-muted-foreground mt-0.5">{selectedSkill.description}</p>
                    </div>
                    <div className={cn("flex items-center gap-2", isMobile && "w-full")}>
                        <button
                            onClick={() => {
                                setImportStep(0); setImportFilePath(''); setImportTitle(''); setImportAuthor(''); setImportResult(null);
                                setView('import');
                            }}
                            className={cn(
                                "flex items-center justify-center gap-1.5 px-3 py-1.5 text-sm bg-primary/10 text-primary rounded-lg hover:bg-primary/20 transition-colors",
                                isMobile && "flex-1"
                            )}
                        >
                            <Upload className="w-4 h-4" /> 导入小说
                        </button>
                        <button
                            onClick={() => handleDelete(selectedSkill.id)}
                            className="p-1.5 text-muted-foreground hover:text-red-400 transition-colors"
                        >
                            <Trash2 className="w-4 h-4" />
                        </button>
                    </div>
                </div>

                <div className={cn("flex-1 overflow-y-auto", isMobile ? "p-3" : "p-6")}>
                    {/* Source novels */}
                    {selectedSkill.source_novels.length > 0 && (
                        <div className="mb-6">
                            <h3 className="text-sm font-medium text-muted-foreground mb-3">来源小说</h3>
                            <div className="space-y-2">
                                {selectedSkill.source_novels.map(novel => (
                                    <div key={novel.id} className={cn(
                                        "flex gap-3 glass-panel border border-border/30 rounded-lg px-4 py-3",
                                        isMobile ? "flex-col items-stretch" : "items-center justify-between"
                                    )}>
                                        <div className="min-w-0">
                                            <span className="font-medium">{novel.title}</span>
                                            <span className="text-sm text-muted-foreground ml-2">{novel.author}</span>
                                            <span className="text-xs text-muted-foreground ml-2">({novel.total_chapters} 章)</span>
                                        </div>
                                        <button
                                            onClick={() => handleReanalyze(novel.id)}
                                            className="flex items-center gap-1 px-2 py-1 text-xs text-primary hover:bg-primary/10 rounded transition-colors"
                                        >
                                            <RefreshCw className="w-3 h-3" /> 重新分析
                                        </button>
                                    </div>
                                ))}
                            </div>
                        </div>
                    )}

                    {/* Capability scores */}
                    {Object.keys(selectedSkill.capability_scores).length > 0 && (
                        <div className="mb-6">
                            <h3 className="text-sm font-medium text-muted-foreground mb-3">能力图谱</h3>
                            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                                {DIMENSIONS.map(dim => {
                                    const score = selectedSkill.capability_scores[dim.id] || 0;
                                    return (
                                        <div key={dim.id} className="flex items-center gap-3 min-w-0">
                                            <span className={`text-xs w-20 ${dim.color}`}>{dim.name}</span>
                                            <div className="flex-1 h-2 bg-muted/30 rounded-full overflow-hidden">
                                                <motion.div
                                                    className="h-full bg-primary rounded-full"
                                                    initial={{ width: 0 }}
                                                    animate={{ width: `${score * 100}%` }}
                                                    transition={{ duration: 0.5, delay: 0.1 }}
                                                />
                                            </div>
                                            <span className="text-xs text-muted-foreground w-8 text-right">{Math.round(score * 100)}%</span>
                                        </div>
                                    );
                                })}
                            </div>
                        </div>
                    )}

                    {/* KB Browser */}
                    <div>
                        <div className={cn("flex gap-3 mb-3", isMobile ? "flex-col" : "items-center justify-between")}>
                            <h3 className="text-sm font-medium text-muted-foreground">
                                技巧知识库 ({filteredEntries.length}/{kbEntries.length} 条)
                            </h3>
                            {selectedIndex && (
                                <button
                                    onClick={() => { setSelectedIndexId(null); setIndexedEntries(null); }}
                                    className="text-xs text-primary hover:text-primary/80 transition-colors"
                                >
                                    清除索引筛选
                                </button>
                            )}
                        </div>
                        {generatedIndexes.length > 0 && (
                            <div className="mb-4 space-y-2">
                                <div className={cn("flex gap-2", isMobile ? "flex-col" : "items-center justify-between")}>
                                    <span className="text-xs text-muted-foreground">执行索引</span>
                                    {selectedIndex && (
                                        <span className={cn("text-xs text-primary truncate", !isMobile && "max-w-[50%]")}>
                                            当前：{selectedIndex.name}
                                        </span>
                                    )}
                                </div>
                                <div className="flex flex-wrap gap-2">
                                    {generatedIndexes.slice(0, 32).map(index => (
                                        <button
                                            key={index.id}
                                            onClick={async () => {
                                                if (!selectedSkill) return;
                                                setSelectedIndexId(index.id);
                                                const entries = await querySkillIndex(selectedSkill.id, index.id);
                                                setIndexedEntries(entries);
                                                setExpandedEntryId(null);
                                            }}
                                            className={`px-2.5 py-1 rounded-lg text-xs transition-colors ${
                                                selectedIndexId === index.id
                                                    ? 'bg-primary text-primary-foreground'
                                                    : 'bg-muted/50 text-muted-foreground hover:text-foreground'
                                            }`}
                                            title={`${index.description} · ${index.entry_ids.length} 条`}
                                        >
                                            {indexTypeLabel[index.index_type] || index.index_type} · {index.query_terms[0] || index.name} ({index.entry_ids.length})
                                        </button>
                                    ))}
                                </div>
                            </div>
                        )}
                        {/* Category tabs */}
                        <div className="flex flex-wrap gap-2 mb-4">
                            <button
                                onClick={() => setKbCategory(null)}
                                className={`px-3 py-1 rounded-lg text-xs transition-colors ${!kbCategory ? 'bg-primary text-primary-foreground' : 'bg-muted/50 text-muted-foreground hover:text-foreground'}`}
                            >
                                全部
                            </button>
                            {DIMENSIONS.map(dim => {
                                const count = kbEntries.filter(e => e.category === dim.id).length;
                                if (count === 0) return null;
                                return (
                                    <button
                                        key={dim.id}
                                        onClick={() => setKbCategory(dim.id)}
                                        className={`px-3 py-1 rounded-lg text-xs transition-colors ${kbCategory === dim.id ? 'bg-primary text-primary-foreground' : 'bg-muted/50 text-muted-foreground hover:text-foreground'}`}
                                    >
                                        {dim.name} ({count})
                                    </button>
                                );
                            })}
                        </div>

                        {/* Entry list */}
                        <div className="space-y-2">
                            {filteredEntries.length === 0 ? (
                                <p className="text-sm text-muted-foreground py-8 text-center">暂无技巧条目</p>
                            ) : filteredEntries.map(entry => (
                                <div key={entry.id} className="glass-panel border border-border/30 rounded-lg overflow-hidden">
                                    <div
                                        className="flex items-center justify-between px-4 py-3 cursor-pointer hover:bg-muted/30 transition-colors"
                                        onClick={() => setExpandedEntryId(expandedEntryId === entry.id ? null : entry.id)}
                                    >
                                        <div className={cn("flex flex-1 min-w-0", isMobile ? "flex-col items-start gap-2" : "items-center gap-3")}>
                                            <span className={`text-xs px-2 py-0.5 rounded ${DIMENSIONS.find(d => d.id === entry.category)?.color || ''} bg-current/10`}>
                                                {dimNameMap[entry.category] || entry.category}
                                            </span>
                                            <span className="font-medium text-sm truncate max-w-full">{entry.name}</span>
                                            <div className="flex items-center gap-1">
                                                {[1,2,3,4,5].map(i => (
                                                    <div key={i} className={`w-1.5 h-1.5 rounded-full ${i <= Math.round(entry.quality_score * 5) ? 'bg-primary' : 'bg-muted/30'}`} />
                                                ))}
                                            </div>
                                        </div>
                                        <ChevronRight className={`w-4 h-4 text-muted-foreground transition-transform ${expandedEntryId === entry.id ? 'rotate-90' : ''}`} />
                                    </div>
                                    <AnimatePresence>
                                        {expandedEntryId === entry.id && (
                                            <motion.div
                                                initial={{ height: 0, opacity: 0 }}
                                                animate={{ height: 'auto', opacity: 1 }}
                                                exit={{ height: 0, opacity: 0 }}
                                                className="overflow-hidden"
                                            >
                                                <div className="px-4 pb-4 pt-1 border-t border-border/20">
                                                    <p className="text-sm text-muted-foreground mb-3">{entry.description}</p>
                                                    {entry.execution_instruction_template && (
                                                        <div className="bg-primary/10 border border-primary/20 rounded-lg p-3 mb-3">
                                                            <h4 className="text-xs font-medium text-primary mb-1">本章执行指令</h4>
                                                            <p className="text-sm text-foreground/85 leading-relaxed">{entry.execution_instruction_template}</p>
                                                        </div>
                                                    )}
                                                    {entry.exemplary_passages.length > 0 && (
                                                        <div className="space-y-3">
                                                            <h4 className="text-xs font-medium text-muted-foreground">范文摘录：</h4>
                                                            {entry.exemplary_passages.map((p, i) => (
                                                                <div key={i} className="bg-muted/20 rounded-lg p-3">
                                                                    <p className="text-sm italic text-foreground/80 leading-relaxed">"{p.text}"</p>
                                                                    {p.technique_notes && (
                                                                        <p className="text-xs text-primary mt-2">{p.technique_notes}</p>
                                                                    )}
                                                                    <p className="text-xs text-muted-foreground mt-1">— 第{p.chapter}章{p.context ? ` · ${p.context}` : ''}</p>
                                                                </div>
                                                            ))}
                                                        </div>
                                                    )}
                                                    {entry.tags.length > 0 && (
                                                        <div className="flex flex-wrap gap-1 mt-3">
                                                            {entry.tags.map(tag => (
                                                                <span key={tag} className="px-2 py-0.5 bg-muted/50 rounded text-xs text-muted-foreground">{tag}</span>
                                                            ))}
                                                        </div>
                                                    )}
                                                    <div className="flex justify-end mt-3">
                                                        <button
                                                            onClick={async (e) => {
                                                                e.stopPropagation();
                                                                const res = await deleteSkillKBEntry(selectedSkill!.id, entry.id, entry.category);
                                                                if (res.success) {
                                                                    setKbEntries(prev => prev.filter(e2 => e2.id !== entry.id));
                                                                    setIndexedEntries(prev => prev ? prev.filter(e2 => e2.id !== entry.id) : prev);
                                                                    const indexes = await listSkillIndexes(selectedSkill!.id);
                                                                    setSkillIndexes(indexes);
                                                                    showToast('条目已删除', 'success');
                                                                }
                                                            }}
                                                            className="text-xs text-muted-foreground hover:text-red-400 transition-colors"
                                                        >
                                                            <Trash2 className="w-3 h-3" />
                                                        </button>
                                                    </div>
                                                </div>
                                            </motion.div>
                                        )}
                                    </AnimatePresence>
                                </div>
                            ))}
                        </div>
                    </div>
                </div>
            </div>
        );
    };

    // === Import Wizard ===
    // Handle preview
    const handlePreview = async () => {
        if (!importFilePath) return;
        setPreviewing(true);
        const data = importTextContent
            ? await previewNovelTextChapters(importDisplayName || importFilePath, importTextContent, importPattern || undefined)
            : await previewNovelChapters(importFilePath, importPattern || undefined);
        setPreviewing(false);
        if (data) {
            setPreviewData(data);
            setImportStep(1);
        } else {
            showToast('预览失败', 'error');
        }
    };

    const renderImportView = () => {
        const patternResults = (previewData?.pattern_results as Array<{name: string; matches: number; first_5: string[]}>) || [];
        const boundaryPreview = previewData?.boundary_table as ChapterBoundaryTable | undefined;

        return (
        <div className="h-full flex flex-col">
            <div className={cn("flex gap-3 border-b border-border/30", isMobile ? "items-start flex-wrap p-3 pb-3" : "items-center p-6 pb-4")}>
                <button
                    onClick={() => { if (importStep > 0) setImportStep(importStep - 1); else setView('detail'); }}
                    className="p-1.5 hover:bg-muted/50 rounded-lg transition-colors"
                >
                    <ChevronLeft className="w-5 h-5" />
                </button>
                <h1 className="text-xl font-bold">导入小说</h1>
                <div className="flex-1" />
                {/* Step indicator */}
                <div className={cn("flex items-center gap-2", isMobile && "w-full overflow-x-auto no-scrollbar pb-1")}>
                    {['选择文件', '预览解析', '配置分析'].map((label, i) => (
                        <div key={i} className="flex items-center gap-1">
                            <div className={`w-6 h-6 rounded-full flex items-center justify-center text-xs font-medium ${i <= importStep ? 'bg-primary text-primary-foreground' : 'bg-muted/50 text-muted-foreground'}`}>
                                {i < importStep ? <Check className="w-3 h-3" /> : i + 1}
                            </div>
                            <span className={`text-xs ${i <= importStep ? 'text-foreground' : 'text-muted-foreground'}`}>{label}</span>
                            {i < 2 && <ChevronRight className="w-3 h-3 text-muted-foreground mx-1" />}
                        </div>
                    ))}
                </div>
            </div>

            <div className={cn("flex-1 overflow-y-auto", isMobile ? "p-3" : "p-6")}>
                {/* Step 0: File selection */}
                {importStep === 0 && (
                    <div className="max-w-lg mx-auto space-y-6">
                        <div>
                            <label className="text-sm text-muted-foreground mb-2 block">选择小说文件 (.txt)</label>
                            <input
                                ref={importFileInputRef}
                                type="file"
                                accept=".txt,text/plain"
                                className="hidden"
                                onChange={handleMobileFileInput}
                            />
                            <div className={cn("flex gap-2", isMobile && "flex-col")}>
                                <input
                                    type="text" value={importDisplayName || importFilePath} readOnly
                                    placeholder="点击右侧按钮选择文件..."
                                    className="flex-1 px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm"
                                />
                                <button onClick={handleSelectFile} className={cn("px-4 py-2 bg-primary text-primary-foreground rounded-lg text-sm hover:bg-primary/90", isMobile && "w-full")}>
                                    浏览...
                                </button>
                            </div>
                        </div>
                        <div>
                            <label className="text-sm text-muted-foreground mb-1 block">书名</label>
                            <input
                                type="text" value={importTitle} onChange={e => setImportTitle(e.target.value)}
                                placeholder="如：射雕英雄传"
                                className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                            />
                        </div>
                        <div>
                            <label className="text-sm text-muted-foreground mb-1 block">作者</label>
                            <input
                                type="text" value={importAuthor} onChange={e => setImportAuthor(e.target.value)}
                                placeholder="如：金庸"
                                className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                            />
                        </div>
                        <div>
                            <label className="text-sm text-muted-foreground mb-1 block">章节分割正则（留空自动检测）</label>
                            <input
                                type="text" value={importPattern} onChange={e => setImportPattern(e.target.value)}
                                placeholder="留空=自动检测，或输入自定义正则"
                                className="w-full px-3 py-2 bg-muted/50 border border-border/50 rounded-lg text-sm font-mono focus:outline-none focus:ring-2 focus:ring-primary/50"
                            />
                            <p className="text-xs text-muted-foreground mt-1">留空将自动尝试多种格式（第X章/节/回/篇/卷/部/集/话、数字章节等）</p>
                        </div>
                        <div className={cn("flex", isMobile ? "justify-stretch" : "justify-end")}>
                            <button
                                onClick={handlePreview}
                                disabled={!importFilePath || previewing}
                                className={cn("flex items-center justify-center gap-2 px-6 py-2 bg-primary text-primary-foreground rounded-lg text-sm hover:bg-primary/90 disabled:opacity-50 transition-colors", isMobile && "w-full")}
                            >
                                {previewing ? <Loader2 className="w-4 h-4 animate-spin" /> : <Search className="w-4 h-4" />}
                                预览解析
                            </button>
                        </div>
                    </div>
                )}

                {/* Step 1: Preview results */}
                {importStep === 1 && previewData && (
                    <div className="max-w-2xl mx-auto space-y-6">
                        {/* File info */}
                        <div className="glass-panel border border-border/30 rounded-lg p-4">
                            <h3 className="text-sm font-medium mb-2">文件信息</h3>
                            <div className={cn("grid gap-2 text-xs text-muted-foreground", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                                <span>总字符数: <strong className="text-foreground">{(previewData.total_chars as number)?.toLocaleString()}</strong></span>
                                <span>行数: <strong className="text-foreground">{(previewData.line_count as number)?.toLocaleString()}</strong></span>
                                <span>换行格式: <strong className="text-foreground">{previewData.line_ending as string}</strong></span>
                                <span>自动检测: <strong className="text-foreground">{previewData.auto_detected_chapters as number} 章</strong></span>
                            </div>
                        </div>

                        {/* Pattern match results */}
                        <div className="glass-panel border border-border/30 rounded-lg p-4">
                            <h3 className="text-sm font-medium mb-3">各模式匹配结果</h3>
                            <div className="space-y-2 max-h-64 overflow-y-auto">
                                {patternResults.map((p, i) => (
                                    <div key={i} className={cn(
                                        `flex gap-3 px-3 py-2 rounded-lg text-xs ${p.matches > 0 ? 'bg-green-500/10 border border-green-500/20' : 'bg-muted/20'}`,
                                        isMobile ? "flex-col" : "items-center"
                                    )}>
                                        <span className="font-medium w-24 flex-shrink-0">{p.name}</span>
                                        <span className={`font-mono w-16 ${p.matches > 0 ? 'text-green-400 font-bold' : 'text-muted-foreground'}`}>
                                            {p.matches} 匹配
                                        </span>
                                        <span className="text-muted-foreground truncate flex-1">
                                            {p.first_5?.length > 0 ? p.first_5.slice(0, 3).join(' | ') : '无匹配'}
                                        </span>
                                    </div>
                                ))}
                            </div>
                        </div>

                        {/* Auto-detected titles preview */}
                        {(previewData.auto_first_5_titles as string[])?.length > 0 && (
                            <div className="glass-panel border border-primary/20 rounded-lg p-4">
                                <h3 className="text-sm font-medium mb-2 text-primary">自动检测到的章节标题预览</h3>
                                <div className="space-y-1">
                                    {(previewData.auto_first_5_titles as string[]).map((t, i) => (
                                        <div key={i} className="text-xs text-foreground font-mono px-2 py-1 bg-muted/30 rounded">{t}</div>
                                    ))}
                                    {(previewData.auto_detected_chapters as number) > 5 && (
                                        <p className="text-xs text-muted-foreground">...还有 {(previewData.auto_detected_chapters as number) - 5} 章</p>
                                    )}
                                </div>
                            </div>
                        )}

                        {boundaryPreview && (
                            <div className="glass-panel border border-blue-500/20 rounded-lg p-4">
                                <div className="flex items-center gap-2 text-blue-400 mb-2">
                                    <BookOpen className="w-4 h-4" />
                                    <span className="text-sm font-medium">章节边界表预览</span>
                                </div>
                                <p className="text-xs text-muted-foreground">
                                    方法: <strong className="text-foreground">{boundaryPreview.detection_method}</strong>
                                    · 置信度: <strong className="text-foreground">{Math.round(boundaryPreview.confidence * 100)}%</strong>
                                    · 总字数: <strong className="text-foreground">{boundaryPreview.total_chars.toLocaleString()}</strong>
                                </p>
                                <div className="mt-3 max-h-44 overflow-y-auto space-y-1">
                                    {boundaryPreview.chapters.slice(0, 12).map(ch => (
                                        <div key={ch.chapter_id} className={cn("grid gap-2 text-xs", isMobile ? "grid-cols-[3rem_1fr]" : "grid-cols-[3rem_1fr_4rem]")}>
                                            <span className="font-mono text-muted-foreground">{ch.filename}</span>
                                            <span className="truncate text-foreground">{ch.title}</span>
                                            <span className={cn("text-right text-muted-foreground", isMobile && "hidden")}>{ch.char_count.toLocaleString()}</span>
                                        </div>
                                    ))}
                                    {boundaryPreview.chapters.length > 12 && (
                                        <div className="text-xs text-muted-foreground">还有 {boundaryPreview.chapters.length - 12} 章将在导入后写入 confirmed 缓存。</div>
                                    )}
                                </div>
                            </div>
                        )}

                        {/* Text preview */}
                        <details className="glass-panel border border-border/30 rounded-lg">
                            <summary className="px-4 py-3 text-sm font-medium cursor-pointer hover:bg-muted/30 transition-colors">
                                文件内容预览（前2000字）
                            </summary>
                            <pre className="px-4 pb-4 text-xs text-muted-foreground whitespace-pre-wrap break-all max-h-64 overflow-y-auto font-mono leading-relaxed">
                                {previewData.preview_first_2000 as string}
                            </pre>
                        </details>

                        {/* Warning if no chapters detected */}
                        {(previewData.auto_detected_chapters as number) <= 1 && (
                            <div className="glass-panel border border-yellow-500/30 rounded-lg p-4">
                                <div className="flex items-start gap-2 text-yellow-400">
                                    <AlertCircle className="w-4 h-4 mt-0.5 flex-shrink-0" />
                                    <div>
                                        <p className="text-sm font-medium">未能自动识别章节</p>
                                        <p className="text-xs text-muted-foreground mt-1">
                                            请查看上方文件预览确认章节标题格式，然后返回上一步手动输入正则表达式。
                                            例如：如果章节格式为"第1章"可输入 <code className="bg-muted/50 px-1 rounded">第\d+章</code>
                                        </p>
                                    </div>
                                </div>
                            </div>
                        )}

                        <div className={cn("flex gap-3", isMobile ? "flex-col-reverse" : "justify-between")}>
                            <button
                                onClick={() => setImportStep(0)}
                                className="px-4 py-2 text-sm text-muted-foreground hover:text-foreground transition-colors"
                            >
                                返回修改正则
                            </button>
                            <button
                                onClick={handleImport}
                                disabled={!importFilePath || !importTitle || importing}
                                className={cn("flex items-center justify-center gap-2 px-6 py-2 bg-primary text-primary-foreground rounded-lg text-sm hover:bg-primary/90 disabled:opacity-50 transition-colors", isMobile && "w-full")}
                            >
                                {importing ? <Loader2 className="w-4 h-4 animate-spin" /> : <Upload className="w-4 h-4" />}
                                确认导入 ({previewData.auto_detected_chapters as number} 章)
                            </button>
                        </div>
                    </div>
                )}

                {/* Step 2: Analysis config */}
                {importStep === 2 && importResult && (
                    <div className="max-w-lg mx-auto space-y-6">
                        <div className="glass-panel border border-green-500/30 rounded-lg p-4">
                            <div className="flex items-center gap-2 text-green-400 mb-2">
                                <Check className="w-5 h-5" />
                                <span className="font-medium">导入成功</span>
                            </div>
                            <p className="text-sm text-muted-foreground">
                                共解析 <strong className="text-foreground">{importResult.total_chapters}</strong> 章
                                {importResult.first_chapter_title && <> · 首章: {importResult.first_chapter_title}</>}
                                {importResult.last_chapter_title && <> · 末章: {importResult.last_chapter_title}</>}
                            </p>
                            <p className="text-xs text-muted-foreground mt-2">
                                章节边界已确认并缓存 · 方法 {importResult.boundary_table.detection_method}
                                · 置信度 {Math.round(importResult.boundary_table.confidence * 100)}%
                            </p>
                        </div>

                        <div>
                            <label className="text-sm text-muted-foreground mb-2 block">分析模式</label>
                            <div className={cn("grid gap-2", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                                {(['coherent_serial', 'fast_parallel'] as AnalysisMode[]).map(mode => (
                                    <button
                                        key={mode}
                                        type="button"
                                        onClick={() => {
                                            setImportAnalysisMode(mode);
                                            if (mode === 'coherent_serial') {
                                                setImportWorkers(1);
                                            } else {
                                                setImportBatchSize(prev => Math.max(prev, 15));
                                                setImportWorkers(prev => Math.max(prev, 3));
                                            }
                                        }}
                                        className={`text-left rounded-lg border px-3 py-2 transition-colors ${
                                            importAnalysisMode === mode
                                                ? 'border-primary/50 bg-primary/10 text-primary'
                                                : 'border-border/30 hover:bg-muted/40'
                                        }`}
                                    >
                                        <div className="text-sm font-medium">{analysisModeLabel[mode]}</div>
                                        <div className="text-xs text-muted-foreground mt-1">
                                            {mode === 'coherent_serial'
                                                ? '按上下文自动装入连续多章，单 Agent 串行滚动记忆'
                                                : '高级旧流程，多批次并行提速'}
                                        </div>
                                    </button>
                                ))}
                            </div>
                        </div>

                        <div>
                            <label className="text-sm text-muted-foreground mb-2 block">
                                {importAnalysisMode === 'coherent_serial' ? '每批章节数' : '每批章节数上限'}
                            </label>
                            <div className="flex items-center gap-3">
                                <input
                                    type="range" min={5} max={30} value={importBatchSize}
                                    onChange={e => setImportBatchSize(Number(e.target.value))}
                                    disabled={importAnalysisMode === 'coherent_serial'}
                                    className="flex-1"
                                />
                                <span className="text-sm font-mono w-16 text-right">
                                    {importAnalysisMode === 'coherent_serial' ? '自动' : importBatchSize}
                                </span>
                            </div>
                            {importAnalysisMode === 'coherent_serial' && (
                                <p className="text-xs text-muted-foreground mt-1">连贯读文由模型上下文、maxTokens、提示词和安全余量自动装箱；仍按章节边界连续串行读取。</p>
                            )}
                        </div>

                        <div>
                            <label className="text-sm text-muted-foreground mb-2 block">并行Worker数</label>
                            <div className="flex items-center gap-3">
                                <input
                                    type="range" min={1} max={5} value={importAnalysisMode === 'coherent_serial' ? 1 : importWorkers}
                                    onChange={e => setImportWorkers(Number(e.target.value))}
                                    disabled={importAnalysisMode === 'coherent_serial'}
                                    className="flex-1"
                                />
                                <span className="text-sm font-mono w-8 text-right">{importAnalysisMode === 'coherent_serial' ? 1 : importWorkers}</span>
                            </div>
                            {importAnalysisMode === 'coherent_serial' && (
                                <p className="text-xs text-muted-foreground mt-1">连贯读文固定单 Agent 串行执行；快速并行仍可手动调高。</p>
                            )}
                        </div>

                        <div>
                            <label className="text-sm text-muted-foreground mb-2 block">分析维度</label>
                            <div className={cn("grid gap-2", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                                {DIMENSIONS.map(dim => (
                                    <label key={dim.id} className="flex items-center gap-2 text-sm cursor-pointer">
                                        <input
                                            type="checkbox"
                                            checked={importDimensions.includes(dim.id)}
                                            onChange={e => {
                                                if (e.target.checked) {
                                                    setImportDimensions(prev => [...prev, dim.id]);
                                                } else {
                                                    setImportDimensions(prev => prev.filter(d => d !== dim.id));
                                                }
                                            }}
                                            className="rounded border-border"
                                        />
                                        <span className={dim.color}>{dim.name}</span>
                                    </label>
                                ))}
                            </div>
                        </div>

                        {/* Model context info */}
                        <div className="glass-panel border border-blue-500/20 rounded-lg p-4">
                            <div className="flex items-center gap-2 text-blue-400 mb-2">
                                <Brain className="w-4 h-4" />
                                <span className="text-sm font-medium">模型上下文</span>
                            </div>
                            {(() => {
                                const budget = getSkillInputBudgetTokens();
                                return (
                                    <div className="space-y-1">
                            {modelContextLoading ? (
                                <p className="text-xs text-muted-foreground flex items-center gap-1.5">
                                    <Loader2 className="w-3 h-3 animate-spin" /> 正在查询模型信息...
                                </p>
                            ) : modelContext ? (
                                <div className="space-y-1">
                                    <p className="text-xs text-muted-foreground">
                                        <strong className="text-foreground">{modelContext.model_name}</strong>
                                        <span className="ml-2 text-muted-foreground/60">({modelContext.provider})</span>
                                    </p>
                                    <p className="text-xs text-muted-foreground">
                                        上下文窗口: <strong className="text-foreground">{(modelContext.context / 1000).toFixed(0)}K</strong> tokens
                                        {modelContext.output > 0 && <> · 最大输出: <strong className="text-foreground">{(modelContext.output / 1000).toFixed(0)}K</strong> tokens</>}
                                    </p>
                                </div>
                            ) : (
                                <p className="text-xs text-muted-foreground">
                                    未查询到模型信息，将按默认 128K 上下文估算
                                </p>
                            )}
                                        <p className="text-xs text-muted-foreground">
                                            有效上下文: <strong className="text-foreground">{(budget.contextTokens / 1000).toFixed(0)}K</strong> tokens
                                            {llmLongContextEnabled && <span className="ml-1 text-primary">（1M 长上下文优先）</span>}
                                        </p>
                                        <p className="text-xs text-muted-foreground">
                                            每批正文预算: ~<strong className="text-foreground">{(calcBatchCharBudget() / 10000).toFixed(1)}万</strong>字符
                                            · 输出上限 <strong className="text-foreground">{(budget.outputTokens / 1000).toFixed(0)}K</strong>
                                            · 安全余量 <strong className="text-foreground">{(budget.safetyMargin / 1000).toFixed(0)}K</strong>
                                        </p>
                                    </div>
                                );
                            })()}
                        </div>

                        {/* Cost estimate */}
                        <div className="glass-panel border border-yellow-500/20 rounded-lg p-4">
                            <div className="flex items-center gap-2 text-yellow-400 mb-2">
                                <AlertCircle className="w-4 h-4" />
                                <span className="text-sm font-medium">预估API调用</span>
                            </div>
                            <p className="text-xs text-muted-foreground">
                                ~<strong className="text-foreground">{estimateBatchCount()}</strong> 次全维度分析
                                （每次覆盖 {importDimensions.length} 个维度）
                                + {importDimensions.length} 次合成 + 1 次总结
                                = 共 ~<strong className="text-foreground">{estimateBatchCount() + importDimensions.length + 1}</strong> 次LLM调用
                            </p>
                            {modelContext && (
                                <p className="text-xs text-muted-foreground mt-1">
                                    批次数根据有效上下文、maxTokens、提示词和安全余量动态计算
                                </p>
                            )}
                        </div>

                        <div className={cn("flex", isMobile ? "justify-stretch" : "justify-end")}>
                            <button
                                onClick={handleStartAnalysis}
                                disabled={importDimensions.length === 0}
                                className={cn("flex items-center justify-center gap-2 px-6 py-2 bg-primary text-primary-foreground rounded-lg text-sm hover:bg-primary/90 disabled:opacity-50 transition-colors", isMobile && "w-full")}
                            >
                                <Play className="w-4 h-4" /> 开始分析
                            </button>
                        </div>
                    </div>
                )}
            </div>
        </div>
        );
    };

    // === Analysis Dashboard ===
    const renderAnalysisView = () => {
        const p = analysisProgress;
        const pct = p && p.total_tasks > 0 ? Math.round((p.completed_tasks / p.total_tasks) * 100) : 0;
        const isDone = p?.phase === 'done';
        const isError = p?.phase === 'error';
        const isCancelled = p?.phase === 'cancelled';

        return (
            <div className="h-full flex flex-col">
                <div className={cn("flex gap-3 border-b border-border/30", isMobile ? "items-start flex-wrap p-3 pb-3" : "items-center p-6 pb-4")}>
                    <button
                        onClick={() => {
                            setView('detail');
                            if (selectedSkillId) loadSkillDetail(selectedSkillId);
                        }}
                        className="p-1.5 hover:bg-muted/50 rounded-lg transition-colors"
                    >
                        <ChevronLeft className="w-5 h-5" />
                    </button>
                    <h1 className="text-xl font-bold">分析进度</h1>
                    <div className="flex-1" />
                    {p?.phase === 'analyzing' && (
                        <span className="flex items-center gap-1.5 text-sm text-yellow-400">
                            <Loader2 className="w-4 h-4 animate-spin" /> 分析中...
                        </span>
                    )}
                    {p?.phase === 'synthesizing' && (
                        <span className="flex items-center gap-1.5 text-sm text-blue-400">
                            <Loader2 className="w-4 h-4 animate-spin" /> 合成中...
                        </span>
                    )}
                    {p?.phase === 'summarizing' && (
                        <span className="flex items-center gap-1.5 text-sm text-purple-400">
                            <Loader2 className="w-4 h-4 animate-spin" /> 生成总结...
                        </span>
                    )}
                    {isDone && <span className="flex items-center gap-1.5 text-sm text-green-400"><Check className="w-4 h-4" /> 完成</span>}
                    {isError && <span className="flex items-center gap-1.5 text-sm text-red-400"><AlertCircle className="w-4 h-4" /> 出错</span>}
                    {isCancelled && <span className="text-sm text-muted-foreground">已取消</span>}
                </div>

                <div className={cn("flex-1 overflow-y-auto", isMobile ? "p-3" : "p-6")}>
                    <div className="max-w-2xl mx-auto space-y-6">
                        {/* Phase detail */}
                        {p?.phase_detail && (
                            <div className={`text-sm px-3 py-2 rounded-lg ${
                                isError ? 'bg-red-500/10 text-red-400' :
                                isCancelled ? 'bg-muted/30 text-muted-foreground' :
                                isDone ? 'bg-green-500/10 text-green-400' :
                                'bg-blue-500/10 text-blue-400'
                            }`}>
                                {p.phase_detail}
                            </div>
                        )}

                        {/* Progress bar */}
                        <div className="glass-panel border border-border/30 rounded-lg px-4 py-3">
                            <div className="text-xs text-muted-foreground">分析模式</div>
                            <div className="text-sm font-medium mt-1">
                                {analysisModeLabel[p?.analysis_mode || 'coherent_serial']}
                            </div>
                        </div>

                        {p?.stage_statuses && p.stage_statuses.length > 0 && (
                            <div className="glass-panel border border-border/30 rounded-lg px-4 py-3">
                                <h3 className="text-sm font-medium text-muted-foreground mb-3">阶段进度</h3>
                                <div className="space-y-2">
                                    {p.stage_statuses.map(stage => (
                                        <div key={stage.id} className="flex items-start gap-3 text-xs">
                                            <span className={`mt-0.5 w-2 h-2 rounded-full flex-shrink-0 ${
                                                stage.status === 'done' ? 'bg-green-400' :
                                                stage.status === 'running' ? 'bg-yellow-400 animate-pulse' :
                                                stage.status === 'error' ? 'bg-red-400' :
                                                stage.status === 'skipped' ? 'bg-muted-foreground/40' :
                                                'bg-muted'
                                            }`} />
                                            <div className="min-w-0 flex-1">
                                                <div className={cn("flex gap-2", isMobile ? "flex-wrap items-start" : "items-center")}>
                                                    <span className="font-medium text-foreground">{stage.name}</span>
                                                    <span className="text-muted-foreground">{stage.status}</span>
                                                    {stage.artifact_path && stage.status !== 'pending' && stage.status !== 'skipped' && (
                                                        <button
                                                            onClick={() => handlePreviewArtifact(stage)}
                                                            className={cn("px-2 py-0.5 rounded text-primary hover:bg-primary/10 transition-colors", !isMobile && "ml-auto")}
                                                        >
                                                            预览产物
                                                        </button>
                                                    )}
                                                </div>
                                                {stage.detail && <p className="text-muted-foreground mt-0.5">{stage.detail}</p>}
                                            </div>
                                        </div>
                                    ))}
                                </div>
                                {(artifactLoading || artifactError || artifactPreview) && (
                                    <div className="mt-4 border-t border-border/30 pt-4">
                                        {artifactLoading && (
                                            <div className="flex items-center gap-2 text-xs text-muted-foreground">
                                                <Loader2 className="w-3 h-3 animate-spin" /> 正在读取阶段产物...
                                            </div>
                                        )}
                                        {artifactError && (
                                            <div className="text-xs text-red-400">{artifactError}</div>
                                        )}
                                        {artifactPreview && selectedArtifactStageId && (
                                            <div className="space-y-3">
                                                <div className={cn("flex gap-2 text-xs text-muted-foreground", isMobile ? "items-start flex-wrap" : "items-center")}>
                                                    <FileText className="w-3 h-3" />
                                                    <span className="truncate">{artifactPreview.path}</span>
                                                    {artifactPreview.size_bytes !== undefined && (
                                                        <span className="font-mono">{(artifactPreview.size_bytes / 1024).toFixed(1)} KB</span>
                                                    )}
                                                </div>
                                                <div className="rounded-lg bg-muted/20 px-3 py-2">
                                                    <div className="text-xs font-medium text-foreground mb-1">作者可读摘要</div>
                                                    <pre className="text-xs text-muted-foreground whitespace-pre-wrap break-words font-sans leading-relaxed">
                                                        {summarizeArtifactPreview(artifactPreview)}
                                                    </pre>
                                                </div>
                                                {artifactPreview.kind === 'directory' && artifactPreview.files.length > 0 && (
                                                    <div className="max-h-36 overflow-y-auto space-y-1">
                                                        {artifactPreview.files.slice(0, 20).map(file => (
                                                            <div key={file.path} className={cn("grid gap-2 text-xs", isMobile ? "grid-cols-1" : "grid-cols-[1fr_5rem]")}>
                                                                <span className="truncate text-foreground">{file.name}</span>
                                                                <span className="text-right font-mono text-muted-foreground">{(file.size_bytes / 1024).toFixed(1)} KB</span>
                                                            </div>
                                                        ))}
                                                    </div>
                                                )}
                                                {artifactPreview.content && (
                                                    <details className="rounded-lg border border-border/30">
                                                        <summary className="px-3 py-2 text-xs cursor-pointer text-muted-foreground hover:text-foreground">
                                                            展开原始产物{artifactPreview.truncated ? '（已截断）' : ''}
                                                        </summary>
                                                        <pre className="px-3 pb-3 text-xs text-muted-foreground whitespace-pre-wrap break-all max-h-80 overflow-y-auto font-mono leading-relaxed">
                                                            {artifactPreview.content}
                                                        </pre>
                                                    </details>
                                                )}
                                            </div>
                                        )}
                                    </div>
                                )}
                            </div>
                        )}

                        {/* Progress bar */}
                        <div>
                            <div className="flex justify-between text-sm mb-2">
                                <span>进度</span>
                                <span>
                                    {pct}% ({p?.completed_tasks || 0}/{p?.total_tasks || 0} 轮)
                                    {(p?.failed_tasks || 0) > 0 && (
                                        <span className="text-red-400 ml-1">({p?.failed_tasks} 失败)</span>
                                    )}
                                </span>
                            </div>
                            <div className="h-4 bg-muted/30 rounded-full overflow-hidden">
                                <motion.div
                                    className={`h-full rounded-full ${(p?.failed_tasks || 0) > 0 ? 'bg-yellow-500' : 'bg-primary'}`}
                                    animate={{ width: `${pct}%` }}
                                    transition={{ duration: 0.5 }}
                                />
                            </div>
                        </div>

                        {/* Worker status */}
                        {p?.current_workers && p.current_workers.length > 0 && (
                            <div className="space-y-2">
                                <h3 className="text-sm font-medium text-muted-foreground">Agent 状态</h3>
                                {p.current_workers.map(w => (
                                    <div key={w.id} className={`glass-panel border rounded-lg px-4 py-3 ${
                                        w.status === 'error' ? 'border-red-500/30' :
                                        w.status === 'retrying' ? 'border-yellow-500/30' :
                                        'border-border/30'
                                    }`}>
                                        <div className={cn("flex gap-3", isMobile ? "flex-wrap items-start" : "items-center")}>
                                            <span className="text-xs font-mono text-muted-foreground w-16">Agent {w.id + 1}</span>
                                            {w.batch_range && <span className="text-xs font-medium text-foreground">{w.batch_range}</span>}
                                            {w.dimension && <span className="text-xs px-2 py-0.5 bg-primary/10 text-primary rounded">{w.dimension}</span>}
                                            <div className="flex-1" />
                                            {w.status === 'analyzing' && (
                                                <span className="flex items-center gap-1 text-xs text-yellow-400">
                                                    <Loader2 className="w-3 h-3 animate-spin" /> 分析中...
                                                </span>
                                            )}
                                            {w.status === 'retrying' && (
                                                <span className="flex items-center gap-1 text-xs text-orange-400">
                                                    <RefreshCw className="w-3 h-3 animate-spin" /> 重试 {w.retry_count}/3
                                                </span>
                                            )}
                                            {w.status === 'error' && (
                                                <span className="flex items-center gap-1 text-xs text-red-400">
                                                    <AlertCircle className="w-3 h-3" /> 失败
                                                </span>
                                            )}
                                            {w.status === 'done' && <span className="text-xs text-green-400">完成</span>}
                                            {w.status === 'idle' && <span className="text-xs text-muted-foreground">等待中</span>}
                                        </div>
                                        {/* Streaming progress bar */}
                                        {w.status === 'analyzing' && w.generated_chars > 0 && (
                                            <div className="mt-2">
                                                <div className="flex items-center gap-2">
                                                    <div className="flex-1 h-1.5 bg-muted/30 rounded-full overflow-hidden">
                                                        <div
                                                            className="h-full bg-yellow-400/60 rounded-full transition-all duration-500"
                                                            style={{ width: `${Math.min(100, (w.generated_chars / 8000) * 100)}%` }}
                                                        />
                                                    </div>
                                                    <span className="text-xs text-muted-foreground font-mono">
                                                        {w.generated_chars > 1000 ? `${(w.generated_chars / 1000).toFixed(1)}K` : w.generated_chars} 字
                                                    </span>
                                                </div>
                                            </div>
                                        )}
                                        {/* Error / retry message */}
                                        {w.error_message && (w.status === 'retrying' || w.status === 'error') && (
                                            <p className={`mt-2 text-xs truncate ${w.status === 'error' ? 'text-red-400/80' : 'text-orange-400/80'}`}>
                                                {w.error_message}
                                            </p>
                                        )}
                                    </div>
                                ))}
                            </div>
                        )}

                        {/* Stats */}
                        <div className={cn("flex gap-4", isMobile && "flex-col")}>
                            <div className="glass-panel border border-border/30 rounded-lg p-4 flex-1">
                                <div className="text-2xl font-bold text-primary">{p?.discovered_techniques || 0}</div>
                                <div className="text-xs text-muted-foreground">已发现技巧</div>
                            </div>
                            {p?.latest_technique && (
                                <div className="glass-panel border border-border/30 rounded-lg p-4 flex-[2]">
                                    <div className="text-sm font-medium truncate">{p.latest_technique}</div>
                                    <div className="text-xs text-muted-foreground">最新发现</div>
                                </div>
                            )}
                        </div>

                        {/* Cancel / Back */}
                        <div className={cn("flex justify-center gap-3", isMobile && "flex-col")}>
                            {(isCancelled || isError) && (
                                <button
                                    onClick={handleResumeAnalysis}
                                    className={cn("flex items-center justify-center gap-2 px-4 py-2 text-sm bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors", isMobile && "w-full")}
                                >
                                    <RefreshCw className="w-4 h-4" /> 继续分析（使用阶段缓存）
                                </button>
                            )}
                            {!isDone && !isCancelled && !isError && (
                                <button
                                    onClick={handleCancelAnalysis}
                                    className={cn("flex items-center justify-center gap-2 px-4 py-2 text-sm text-red-400 hover:bg-red-500/10 rounded-lg transition-colors", isMobile && "w-full")}
                                >
                                    <Square className="w-4 h-4" /> 取消分析
                                </button>
                            )}
                            {(isDone || isCancelled || isError) && (
                                <button
                                    onClick={() => {
                                        setView('detail');
                                        if (selectedSkillId) loadSkillDetail(selectedSkillId);
                                    }}
                                    className={cn("flex items-center justify-center gap-2 px-4 py-2 text-sm bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors", isMobile && "w-full")}
                                >
                                    查看结果
                                </button>
                            )}
                        </div>
                    </div>
                </div>
            </div>
        );
    };

    return (
        <div className={cn("h-full", isMobile && "overflow-hidden")}>
            {view === 'list' && renderListView()}
            {view === 'detail' && renderDetailView()}
            {view === 'import' && renderImportView()}
            {view === 'analysis' && renderAnalysisView()}
        </div>
    );
}
