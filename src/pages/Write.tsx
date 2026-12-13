import { useState, useEffect, useRef, useCallback, useMemo, type TouchEvent, type WheelEvent } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { AlignLeft, Sparkles, PanelRightClose, PanelRightOpen, Check, RefreshCw, ChevronRight, ChevronDown, ArrowUp, ArrowDown, FileText, StopCircle, Brain, X, ShieldCheck, AlertTriangle, Copy, Bug, RotateCcw, ShieldAlert } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useAppStore } from '../store';
import { showToast } from '../components/ui/ToastContainer';
import { appAlert, appConfirm } from '../components/ui/AppDialog';
import { aiReviewWriteQuality, appendProjectStyleSample, applyStateDelta, cancelAgentWrite, checkStateDeltaSync, checkWriteQuality, ensureProjectStyleSkill, listSkills, previewChapterContext, previewStateDelta, rollbackStateDeltaForChapter, saveChapter, type AgentRunEvent, type GenericResult, type AiQualityReviewReport, type ChapterContextPreview, type QualityContext, type QualityReport, type QualityStatus, type SkillMeta, type StateDeltaApplyReport, type StateDeltaReport, type StateDeltaRollbackReport, type StateDeltaSyncStatus } from '../lib/api';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';
import { completedAgentStory, buildChapterConfirmation, buildQualityRevisionUserPrompt, buildWritingSystemPrompt, buildWritingUserPrompt, WRITING_PROMPT_VERSION, type AiQualityReviewHistoryItem } from '../lib/writingPrompt';
import { isMobilePlatform } from '../lib/platform';
import { cn } from '../lib/utils';

// 借用大纲页面的类型定义，也可将其抽取为公共类型
interface OutlineNode {
    id: string;
    level: number;
    title: string;
    summary: string;
    status: 'not_started' | 'in_progress' | 'completed' | 'revised';
    key_events: string[];
    characters_involved: string[];
    custom_requirements?: string;
    children?: OutlineNode[];
    isExpanded?: boolean;
}

interface OutlineData {
    title: string;
    total_target_chapters: number;
    volumes: OutlineNode[];
}

type RightPanelMode = 'draft' | 'review' | 'memory';

type AgentMetrics = NonNullable<Exclude<AgentRunEvent['payload'], string>['metrics']>;

function summarizeAgentReview(metrics: AgentMetrics, requested: boolean) {
    // Only display known labels and numeric counts. Never echo model text,
    // excerpts or unrecognized values from the event.
    const labels = new Map<string, string>([
        ['continuity_conflict', '前文冲突'], ['character_state_conflict', '人物状态冲突'],
        ['motivation_gap', '人物动机'], ['causal_gap', '因果衔接'],
        ['shallow_required_beat', '必写点展开不足'], ['opening_replay', '开头复述'],
        ['repeated_paragraph', '段落重复'], ['repeated_phrase_loop', '短语循环'],
        ['garbled_text', '乱码'], ['plot_thread_regression', '伏笔倒退'],
        ['timeline_order_anomaly', '时间顺序'], ['abnormal_finish_reason', '生成异常结束'],
        ['too_short_output', '正文过短'], ['empty_output', '正文为空'],
        ['story_tag_unclosed', '正文标签未闭合'], ['story_tag_malformed', '正文标签异常'],
        ['story_tag_empty', '正文标签为空'], ['custom_forbidden_phrase', '命中禁用词'],
    ]);
    const issues = (codes?: string[] | null) => Array.isArray(codes)
        ? [...new Set(codes.map(code => labels.get(code) ?? '其他问题'))].join('、') : '';
    const enabled = metrics.semantic_review_enabled ?? requested;
    const blocked = issues(metrics.blocked_rule_codes);
    const missing = metrics.missing_literal_count ?? 0;
    const uncovered = Array.isArray(metrics.uncovered_beat_numbers)
        ? [...new Set(metrics.uncovered_beat_numbers.filter(n => Number.isSafeInteger(n) && n > 0))] : [];
    const semantic = issues(metrics.semantic_issue_codes);
    const reminders: string[] = [];
    if (blocked) reminders.push(`本地阻断（${blocked}）`);
    if (Number.isSafeInteger(missing) && missing > 0) reminders.push(`缺少 ${missing} 个指定原词`);
    if (uncovered.length) reminders.push(`必写点第 ${uncovered.join('、')} 项未覆盖`);
    if (semantic) reminders.push(`需复核${semantic}`);
    const status = !enabled ? '未启用语义审稿'
        : metrics.semantic_review_status === 'pass' ? (reminders.length ? '语义审稿已完成' : '语义审稿通过')
            : metrics.semantic_review_status === 'warning' ? '语义审稿发现待改进项'
                : metrics.semantic_review_status === 'blocked' ? '语义审稿发现严重问题'
                    : '语义审稿未完成，尚未确认通过';
    if (enabled && !metrics.semantic_review_status) reminders.push('语义审稿未完成');
    else if (enabled && !semantic && !uncovered.length && metrics.semantic_review_status !== 'pass') reminders.push(status);
    const score = enabled && typeof metrics.semantic_review_score === 'number'
        ? `，评分 ${metrics.semantic_review_score}/100` : '';
    const coverage = enabled && typeof metrics.semantic_beats_total === 'number'
        && typeof metrics.semantic_beats_covered === 'number' && metrics.semantic_beats_total > 0
        ? `，必写点 ${metrics.semantic_beats_covered}/${metrics.semantic_beats_total}` : '';
    return { summary: `${status}${score}${coverage}`, reminder: reminders.join('，') };
}

const splitDraftLines = (text: string) => text
    .split(/\r?\n/)
    .map(item => item.trim())
    .filter(Boolean);

const REQUIRED_BEAT_LABELS = [
    '关键事件',
    '必写点',
    '必写剧情',
    '剧情点',
    'key_events',
    'required_beats',
    'required beats',
];

const CONTRACT_METADATA_LABELS = [
    '初始化锚点',
    '章节功能',
    '场景功能',
    '章尾钩子',
    '结尾钩子',
    '连续性说明',
    '衔接说明',
    '本章禁写',
    '禁写事项',
    '禁止事项',
    '不能写',
    '约束',
    'scene_function',
    'chapter_role',
    'ending_hook',
    'continuity_note',
    'forbidden_moves',
];

const splitRequirementItems = (text: string) => text
    .split(/[；;]/)
    .map(item => item.trim())
    .filter(Boolean);

const previewString = (value: unknown) => typeof value === 'string' ? value.trim() : '';

const previewStringList = (value: unknown) => Array.isArray(value)
    ? value.map(item => previewString(item)).filter(Boolean)
    : [];

const truncatePreviewText = (value: string, max = 90) => (
    value.length > max ? `${value.slice(0, max)}…` : value
);

const splitLabeledLine = (line: string): [string, string] | null => {
    const match = line.match(/^([^:：]{1,40})[:：](.+)$/);
    if (!match) return null;
    return [match[1].trim().toLowerCase(), match[2].trim()];
};

const splitRequiredBeatLines = (text: string) => {
    const beats: string[] = [];
    splitDraftLines(text).forEach(line => {
        const labeled = splitLabeledLine(line);
        if (labeled) {
            const [label, value] = labeled;
            if (REQUIRED_BEAT_LABELS.some(prefix => label.includes(prefix))) {
                beats.push(...splitRequirementItems(value));
            } else if (!CONTRACT_METADATA_LABELS.some(prefix => label.includes(prefix))) {
                beats.push(line);
            }
        } else {
            beats.push(...splitRequirementItems(line));
        }
    });
    return beats.filter(Boolean);
};

const getQualityStatusFromIssues = (issues: QualityReport['issues']): QualityReport['status'] => {
    if (issues.some(issue => issue.severity === 'blocked')) return 'blocked';
    if (issues.length > 0) return 'warning';
    return 'pass';
};

const AI_RESOLVABLE_QUALITY_CODES = new Set([
    'required_beats_missing',
    'opening_bridge_missing',
    'opening_bridge_recap',
    'mechanical_ending_plan',
]);

const isAiResolvableQualityIssue = (issue: QualityReport['issues'][number]) => (
    issue.severity === 'warning' && AI_RESOLVABLE_QUALITY_CODES.has(issue.code)
);

const dedupeSuggestedActions = (issues: QualityReport['issues']) => {
    const actions: string[] = [];
    issues.forEach(issue => {
        const action = issue.suggested_action?.trim();
        if (action && !actions.includes(action)) {
            actions.push(action);
        }
    });
    return actions;
};

const mergeQualityStatus = (
    localStatus?: QualityStatus,
    aiStatus?: QualityStatus,
    aiStale?: boolean,
): QualityStatus | undefined => {
    if (!localStatus) return undefined;
    if (localStatus === 'blocked' || (!aiStale && aiStatus === 'blocked')) return 'blocked';
    if (localStatus === 'warning' || (!aiStale && aiStatus === 'warning')) return 'warning';
    return localStatus;
};

const applyAiReviewToLocalReport = (
    localReport: QualityReport,
    aiReport: AiQualityReviewReport,
): QualityReport => {
    const aiSemanticPass = aiReport.status === 'pass' && aiReport.issues.length === 0;
    const review = aiReport.required_beat_review;
    let nextRequiredBeatsMissing = localReport.metrics.required_beats_missing;
    const canUseRequiredBeatReview = Boolean(
        review
        && localReport.metrics.required_beats_total > 0
        && (
            review.total >= localReport.metrics.required_beats_total
            || (review.coverage?.length || 0) >= localReport.metrics.required_beats_total
            || (review.missing || []).length > 0
            || review.covered > 0
        )
    );

    if (review && canUseRequiredBeatReview) {
        const explicitMissing = (review.missing || []).map(item => item.trim()).filter(Boolean);
        const coverageMissing = (review.coverage || [])
            .filter(item => !item.covered)
            .map(item => item.beat.trim())
            .filter(Boolean);
        const effectiveMissing = explicitMissing.length > 0 ? explicitMissing : coverageMissing;
        const inferredMissingCount = Math.max(0, review.total - review.covered);
        nextRequiredBeatsMissing = Math.min(
            localReport.metrics.required_beats_total,
            effectiveMissing.length || inferredMissingCount,
        );
    } else if (aiSemanticPass) {
        nextRequiredBeatsMissing = 0;
    }

    const shouldClearSemanticWarnings = aiSemanticPass;
    const baseIssues = localReport.issues.filter(issue => {
        if (issue.code === 'required_beats_missing') {
            return nextRequiredBeatsMissing > 0;
        }
        if (shouldClearSemanticWarnings && isAiResolvableQualityIssue(issue)) {
            return false;
        }
        return true;
    });

    const hadRequiredBeatIssue = localReport.issues.some(issue => issue.code === 'required_beats_missing');
    const shouldRewriteRequiredBeatIssue = hadRequiredBeatIssue
        && nextRequiredBeatsMissing > 0
        && nextRequiredBeatsMissing < localReport.metrics.required_beats_missing;

    const effectiveMissing = review
        ? [
            ...(review.missing || []),
            ...(review.coverage || []).filter(item => !item.covered).map(item => item.beat),
        ].map(item => item.trim()).filter(Boolean)
        : [];

    const issues: QualityReport['issues'] = shouldRewriteRequiredBeatIssue
        ? [
            ...baseIssues.filter(issue => issue.code !== 'required_beats_missing'),
            {
                code: 'required_beats_missing',
                severity: 'warning',
                message: 'AI 复核后仍有必写剧情点可能未形成有效场景。',
                evidence: effectiveMissing.slice(0, 6).join('；'),
                suggested_action: '按 AI 复检缺失项补写后重新质检。',
            },
        ]
        : baseIssues;

    const nextReport: QualityReport = {
        ...localReport,
        status: getQualityStatusFromIssues(issues),
        issues,
        metrics: {
            ...localReport.metrics,
            required_beats_missing: nextRequiredBeatsMissing,
        },
        suggested_actions: dedupeSuggestedActions(issues),
    };

    const changed = nextReport.status !== localReport.status
        || nextReport.metrics.required_beats_missing !== localReport.metrics.required_beats_missing
        || nextReport.issues.length !== localReport.issues.length
        || nextReport.issues.some((issue, index) => issue.code !== localReport.issues[index]?.code || issue.message !== localReport.issues[index]?.message);

    if (!changed) {
        return localReport;
    }
    return nextReport;
};

const AI_QUALITY_HISTORY_LIMIT = 8;

const hashTextForHistory = (text: string) => {
    let hash = 2166136261;
    for (let index = 0; index < text.length; index++) {
        hash ^= text.charCodeAt(index);
        hash = Math.imul(hash, 16777619);
    }
    return `${text.length.toString(36)}-${(hash >>> 0).toString(16).padStart(8, '0')}`;
};

const normalizeHistoryText = (value?: string) => (value || '').trim();

const normalizeHistoryIssues = (issues: AiQualityReviewReport['issues']) => issues
    .slice(0, 10)
    .map(issue => ({
        code: normalizeHistoryText(issue.code),
        severity: normalizeHistoryText(issue.severity),
        message: normalizeHistoryText(issue.message),
        evidence: normalizeHistoryText(issue.evidence) || undefined,
        suggested_action: normalizeHistoryText(issue.suggested_action) || undefined,
    }))
    .filter(issue => issue.code || issue.message);

const createAiQualityHistoryEntry = (
    report: AiQualityReviewReport,
    localReport: QualityReport,
    draft: string,
): AiQualityReviewHistoryItem => {
    const missingRequiredBeats = [
        ...(report.required_beat_review?.missing || []),
        ...((report.required_beat_review?.coverage || [])
            .filter(item => !item.covered)
            .map(item => item.beat)),
    ]
        .map(item => normalizeHistoryText(item))
        .filter((item, index, items) => Boolean(item) && items.indexOf(item) === index)
        .slice(0, 12);

    const checkedAt = new Date().toISOString();
    const contentHash = hashTextForHistory(draft);
    return {
        id: `${Date.now()}-${hashTextForHistory(`${report.status}|${report.score}|${report.summary}|${contentHash}`)}`,
        checkedAt,
        contentHash,
        contentChars: draft.replace(/\s/g, '').length,
        localStatus: localReport.status,
        status: report.status,
        score: report.score,
        summary: normalizeHistoryText(report.summary),
        issues: normalizeHistoryIssues(report.issues),
        suggested_actions: (report.suggested_actions || [])
            .map(item => normalizeHistoryText(item))
            .filter(Boolean)
            .slice(0, 10),
        missing_required_beats: missingRequiredBeats,
    };
};

const getAiQualityHistoryStorageKey = (
    projectPath?: string | null,
    volumeId?: string,
    chapterId?: string,
) => {
    if (!projectPath || !volumeId || !chapterId) return null;
    return `zhimeng.ai_quality_history.v1.${hashTextForHistory(projectPath)}.${hashTextForHistory(volumeId)}.${hashTextForHistory(chapterId)}`;
};

const normalizeStoredAiQualityHistory = (value: unknown): AiQualityReviewHistoryItem[] => {
    if (!Array.isArray(value)) return [];
    return value
        .map((item): AiQualityReviewHistoryItem | null => {
            if (!item || typeof item !== 'object') return null;
            const record = item as Partial<AiQualityReviewHistoryItem>;
            if (!record.id || !record.checkedAt || !record.contentHash) return null;
            return {
                id: String(record.id),
                checkedAt: String(record.checkedAt),
                contentHash: String(record.contentHash),
                contentChars: Number(record.contentChars || 0),
                localStatus: String(record.localStatus || 'unknown'),
                status: String(record.status || 'warning'),
                score: Number(record.score || 0),
                summary: String(record.summary || ''),
                issues: Array.isArray(record.issues) ? record.issues.map(issue => ({
                    code: String(issue.code || ''),
                    severity: String(issue.severity || 'warning'),
                    message: String(issue.message || ''),
                    evidence: issue.evidence ? String(issue.evidence) : undefined,
                    suggested_action: issue.suggested_action ? String(issue.suggested_action) : undefined,
                })).filter(issue => issue.code || issue.message) : [],
                suggested_actions: Array.isArray(record.suggested_actions)
                    ? record.suggested_actions.map(String).filter(Boolean)
                    : [],
                missing_required_beats: Array.isArray(record.missing_required_beats)
                    ? record.missing_required_beats.map(String).filter(Boolean)
                    : [],
            };
        })
        .filter((item): item is AiQualityReviewHistoryItem => Boolean(item))
        .slice(-AI_QUALITY_HISTORY_LIMIT);
};

const readAiQualityHistory = (storageKey: string | null): AiQualityReviewHistoryItem[] => {
    if (!storageKey || typeof window === 'undefined') return [];
    try {
        return normalizeStoredAiQualityHistory(JSON.parse(window.localStorage.getItem(storageKey) || '[]'));
    } catch {
        return [];
    }
};

const writeAiQualityHistory = (storageKey: string | null, history: AiQualityReviewHistoryItem[]) => {
    if (!storageKey || typeof window === 'undefined') return;
    try {
        window.localStorage.setItem(storageKey, JSON.stringify(history.slice(-AI_QUALITY_HISTORY_LIMIT)));
    } catch (error) {
        console.warn('保存 AI 质检历史失败', error);
    }
};

const appendAiQualityHistory = (
    history: AiQualityReviewHistoryItem[],
    entry: AiQualityReviewHistoryItem,
) => {
    const fingerprint = `${entry.contentHash}|${entry.status}|${entry.score}|${entry.summary}`;
    const next = history.filter(item => `${item.contentHash}|${item.status}|${item.score}|${item.summary}` !== fingerprint);
    return [...next, entry].slice(-AI_QUALITY_HISTORY_LIMIT);
};

const getRepairAiQualityHistory = (
    history: AiQualityReviewHistoryItem[],
    activeReview: AiQualityReviewReport | null,
    currentDraft: string,
) => {
    const currentHash = hashTextForHistory(currentDraft);
    return history
        .filter(item => {
            if (!activeReview) return true;
            return !(
                item.contentHash === currentHash
                && item.status === activeReview.status
                && item.score === activeReview.score
                && item.summary === activeReview.summary
            );
        })
        .filter(item => (
            item.status !== 'pass'
            || item.issues.length > 0
            || item.missing_required_beats.length > 0
            || item.suggested_actions.length > 0
        ))
        .slice(-5);
};

const chapterFilename = (title: string) => `${title.replace(/[\\/:*?"<>|]/g, '_')}.md`;

const createAgentGenerationId = () => {
    const randomBytes = crypto.getRandomValues(new Uint8Array(16));
    return Array.from(randomBytes, byte => byte.toString(16).padStart(2, '0')).join('');
};

const contractFields = (preview: ChapterContextPreview) => {
    const contract = preview.chapter_contract;
    return {
        targetWords: contract?.target_words ? String(contract.target_words) : '',
        sceneFunction: contract?.scene_function || '',
        emotionalTarget: contract?.emotional_target || '',
        requiredBeats: splitRequiredBeatLines((contract?.required_beats || []).join('\n')).join('\n'),
        forbiddenMoves: (contract?.forbidden_moves || []).join('\n'),
        endingHook: contract?.ending_hook || '',
    };
};

const splitConfigLines = (text: string) => text
    .split(/[\n,，]/)
    .map(term => term.trim())
    .filter(Boolean);

export function Write() {
    const { projectPath, bookTitle, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, llmMaxTokens, qualityRuleConfig, writingSkillInjectionEnabled, projectStyleSkillEnabled, projectStyleSkillAutoUpdate, setWritingSkillInjectionEnabled, setProjectStyleSkillEnabled, setProjectStyleSkillAutoUpdate, pendingChapterId, setPendingChapterId, activeSkillIds, setActiveSkillIds, addLlmDebugLog } = useAppStore();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const isMobile = isMobilePlatform();

    // 状态管理
    const [content, setContent] = useState('');
    const [outline, setOutline] = useState<OutlineNode[]>([]);
    const [selectedChapter, setSelectedChapter] = useState<{ volId: string, chapId: string, node: OutlineNode, volTitle: string } | null>(null);
    const [isSidebarOpen, setIsSidebarOpen] = useState(!isMobile);     // 右侧边栏 AI
    const [isLeftSidebarOpen, setIsLeftSidebarOpen] = useState(!isMobile); // 左侧边栏 目录
    const [isGenerating, setIsGenerating] = useState(false);
    const [isCancellingGeneration, setIsCancellingGeneration] = useState(false);
    const [isAgentRunStarted, setIsAgentRunStarted] = useState(false);
    const [generationMode, setGenerationMode] = useState<'write' | 'quality-repair'>('write');
    const [isSaving, setIsSaving] = useState(false);
    const [autoRevise, setAutoRevise] = useState(true);
    const [semanticReview, setSemanticReview] = useState(true);
    const [resumeResearch, setResumeResearch] = useState(true);
    // 临时预览和编辑稿分开，任何草稿、截断或错误都不能触发正文自动保存。
    const [storyPreview, setStoryPreview] = useState('');
    const [agentActions, setAgentActions] = useState<string[]>([]);
    const [agentReviewReminder, setAgentReviewReminder] = useState('');
    const [localKeyEvents, setLocalKeyEvents] = useState('');
    const [localCustomReqs, setLocalCustomReqs] = useState('');
    const [isApplyingStateDelta, setIsApplyingStateDelta] = useState(false);
    const [stateDeltaApplyReport, setStateDeltaApplyReport] = useState<StateDeltaApplyReport | null>(null);
    const [selectedStateDeltaIndices, setSelectedStateDeltaIndices] = useState<number[]>([]);
    const [stateDeltaSyncStatus, setStateDeltaSyncStatus] = useState<StateDeltaSyncStatus | null>(null);
    const [stateDeltaRollbackReport, setStateDeltaRollbackReport] = useState<StateDeltaRollbackReport | null>(null);
    const [isCheckingStateDeltaSync, setIsCheckingStateDeltaSync] = useState(false);
    const [isRollingBackStateDelta, setIsRollingBackStateDelta] = useState(false);

    // 写作技能
    const [availableSkills, setAvailableSkills] = useState<SkillMeta[]>([]);
    const [showSkillPicker, setShowSkillPicker] = useState(false);
    const [contextPreview, setContextPreview] = useState<ChapterContextPreview | null>(null);
    const [isLoadingContextPreview, setIsLoadingContextPreview] = useState(false);
    const [contextPreviewError, setContextPreviewError] = useState('');
    const [contextPreviewStale, setContextPreviewStale] = useState(false);
    const [contractDraft, setContractDraft] = useState({
        targetWords: '',
        sceneFunction: '',
        emotionalTarget: '',
        requiredBeats: '',
        forbiddenMoves: '',
        endingHook: '',
    });
    const [isContractConfirmed, setIsContractConfirmed] = useState(false);
    const [confirmedContextSignature, setConfirmedContextSignature] = useState<string | null>(null);
    const [confirmedContractAt, setConfirmedContractAt] = useState<string | null>(null);
    const [qualityReport, setQualityReport] = useState<QualityReport | null>(null);
    const [isCheckingQuality, setIsCheckingQuality] = useState(false);
    const [qualityError, setQualityError] = useState('');
    const [isQualityStale, setIsQualityStale] = useState(false);
    const [qualityCheckedAt, setQualityCheckedAt] = useState('');
    const [aiQualityReport, setAiQualityReport] = useState<AiQualityReviewReport | null>(null);
    const [isAiReviewingQuality, setIsAiReviewingQuality] = useState(false);
    const [aiQualityError, setAiQualityError] = useState('');
    const [isAiQualityStale, setIsAiQualityStale] = useState(false);
    const [aiQualityCheckedAt, setAiQualityCheckedAt] = useState('');
    const [aiQualityHistory, setAiQualityHistory] = useState<AiQualityReviewHistoryItem[]>([]);
    const [stateDeltaReport, setStateDeltaReport] = useState<StateDeltaReport | null>(null);
    const [isPreviewingStateDelta, setIsPreviewingStateDelta] = useState(false);
    const [stateDeltaError, setStateDeltaError] = useState('');
    const [rightPanelMode, setRightPanelMode] = useState<RightPanelMode>('draft');
    const showDraftPanel = rightPanelMode === 'draft';
    const showReviewPanel = rightPanelMode === 'review';
    const showMemoryPanel = rightPanelMode === 'memory';
    const effectiveActiveSkillIds = writingSkillInjectionEnabled ? activeSkillIds : [];
    const activeSkills = effectiveActiveSkillIds
        .map(id => availableSkills.find(skill => skill.id === id))
        .filter((skill): skill is SkillMeta => Boolean(skill));
    const activeSkillSignature = effectiveActiveSkillIds.join('|');
    const aiQualityHistoryStorageKey = useMemo(
        () => getAiQualityHistoryStorageKey(projectPath, selectedChapter?.volId, selectedChapter?.chapId),
        [projectPath, selectedChapter?.chapId, selectedChapter?.volId],
    );

    // 自动保存 + dirty 标记
    const [isDirty, setIsDirty] = useState(false);
    const [autoSaveStatus, setAutoSaveStatus] = useState<string>('');
    const autoSaveTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const savedContentRef = useRef<string>(''); // 上次保存的内容快照
    const chapterRevision = useRef(0);
    const contentRevision = useRef(0);
    const editorRef = useRef<HTMLTextAreaElement | null>(null);
    const editorScrollFrameRef = useRef<number | null>(null);
    const shouldFollowGenerationRef = useRef(true);
    const activeGenerationIdRef = useRef<string | null>(null);
    const editorTouchYRef = useRef<number | null>(null);
    const activeSkillIdsRef = useRef<string[]>(activeSkillIds);

    useEffect(() => {
        activeSkillIdsRef.current = activeSkillIds;
    }, [activeSkillIds]);

    useEffect(() => {
        setAiQualityHistory(readAiQualityHistory(aiQualityHistoryStorageKey));
    }, [aiQualityHistoryStorageKey]);

    const scrollEditorToBottom = useCallback(() => {
        if (!editorRef.current) return;
        if (editorScrollFrameRef.current !== null) {
            window.cancelAnimationFrame(editorScrollFrameRef.current);
        }
        editorScrollFrameRef.current = window.requestAnimationFrame(() => {
            const editor = editorRef.current;
            if (!editor) return;
            editor.scrollTop = editor.scrollHeight;
            editorScrollFrameRef.current = null;
        });
    }, []);

    useEffect(() => {
        if (!storyPreview || !shouldFollowGenerationRef.current) return;
        scrollEditorToBottom();
    }, [storyPreview, scrollEditorToBottom]);

    useEffect(() => () => {
        const running = activeGenerationIdRef.current;
        activeGenerationIdRef.current = null;
        if (running) void cancelAgentWrite(running);
        if (editorScrollFrameRef.current !== null) {
            window.cancelAnimationFrame(editorScrollFrameRef.current);
        }
    }, [projectPath]);

    const handleEditorScroll = useCallback(() => {
        if (!isGenerating || !editorRef.current) return;
        const editor = editorRef.current;
        const distanceToBottom = editor.scrollHeight - editor.scrollTop - editor.clientHeight;
        shouldFollowGenerationRef.current = distanceToBottom < 140;
    }, [isGenerating]);

    // 正文滚动到顶/底时阻止事件继续传给页面，避免读文时带动整页滚动。
    const shouldTrapEditorScrollBoundary = (editor: HTMLTextAreaElement, deltaY: number) => {
        if (deltaY === 0 || editor.scrollHeight <= editor.clientHeight + 1) {
            return false;
        }
        const atTop = editor.scrollTop <= 0;
        const atBottom = editor.scrollTop + editor.clientHeight >= editor.scrollHeight - 1;
        return (deltaY < 0 && atTop) || (deltaY > 0 && atBottom);
    };

    const handleEditorWheel = useCallback((event: WheelEvent<HTMLTextAreaElement>) => {
        if (!shouldTrapEditorScrollBoundary(event.currentTarget, event.deltaY)) return;
        event.preventDefault();
        event.stopPropagation();
    }, []);

    const handleEditorTouchStart = useCallback((event: TouchEvent<HTMLTextAreaElement>) => {
        editorTouchYRef.current = event.touches[0]?.clientY ?? null;
    }, []);

    const handleEditorTouchMove = useCallback((event: TouchEvent<HTMLTextAreaElement>) => {
        const lastY = editorTouchYRef.current;
        const currentY = event.touches[0]?.clientY;
        if (lastY === null || currentY === undefined) return;
        const deltaY = lastY - currentY;
        editorTouchYRef.current = currentY;
        if (!shouldTrapEditorScrollBoundary(event.currentTarget, deltaY)) return;
        event.preventDefault();
        event.stopPropagation();
    }, []);

    const promoteActiveSkill = useCallback((skillId: string) => {
        const current = activeSkillIdsRef.current;
        const next = [skillId, ...current.filter(id => id !== skillId)];
        if (current.length === next.length && current.every((id, index) => id === next[index])) {
            return;
        }
        activeSkillIdsRef.current = next;
        setActiveSkillIds(next);
    }, [setActiveSkillIds]);

    // 共享辅助：更新大纲中章节状态
    const updateChapterStatus = useCallback(async (chap: OutlineNode, newStatus: string) => {
        if (!projectPath) return;
        try {
            await invoke('update_outline_node', {
                projectPath,
                nodeId: chap.id,
                title: chap.title,
                summary: chap.summary,
                status: newStatus,
                keyEvents: chap.key_events || [],
                charactersInvolved: chap.characters_involved || [],
                customRequirements: chap.custom_requirements || ''
            });
            // 同步更新本地大纲状态
            setOutline(prev => prev.map(vol => ({
                ...vol,
                children: vol.children?.map(c =>
                    c.id === chap.id ? { ...c, status: newStatus as any } : c
                )
            })));
        } catch (e) {
            console.error('更新章节状态失败:', e);
        }
    }, [projectPath]);

    const getSelectedChapterIndex = useCallback(() => {
        if (!selectedChapter) return undefined;
        let index = 1;
        for (const volume of outline) {
            const chapters = volume.children?.filter(c => c.level === 2) || [];
            for (const chapter of chapters) {
                if (chapter.id === selectedChapter.chapId) return index;
                index += 1;
            }
        }
        return undefined;
    }, [outline, selectedChapter]);

    const getSelectedVolumeChapterIndex = useCallback(() => {
        if (!selectedChapter) return undefined;
        const currentVol = outline.find(v => v.id === selectedChapter.volId);
        const chaptersInVol = currentVol?.children?.filter(c => c.level === 2) || [];
        const index = chaptersInVol.findIndex(c => c.id === selectedChapter.chapId) + 1;
        return index > 0 ? index : undefined;
    }, [outline, selectedChapter]);

    // The backend scopes reading by the position inside this volume. The
    // whole-book index is only used in the prose prompt and chapter labels.
    const chapterTarget = useMemo(() => {
        const chapterIndex = getSelectedVolumeChapterIndex();
        if (!selectedChapter || !chapterIndex) return null;
        return {
            volumeTitle: selectedChapter.volTitle,
            volumeFolder: selectedChapter.volTitle.replace(/[\\/:*?"<>|]/g, '_'),
            chapterTitle: selectedChapter.node.title,
            chapterId: selectedChapter.chapId,
            chapterFilename: chapterFilename(selectedChapter.node.title),
            chapterIndex,
            involvedCharacters: selectedChapter.node.characters_involved || [],
        };
    }, [getSelectedVolumeChapterIndex, selectedChapter]);

    const requestChapterContext = useCallback(async () => {
        if (!projectPath || !chapterTarget) return null;
        const preview = await previewChapterContext(
            projectPath,
            chapterTarget.volumeTitle,
            chapterTarget.volumeFolder,
            chapterTarget.chapterTitle,
            chapterTarget.chapterId,
            chapterTarget.chapterFilename,
            chapterTarget.chapterIndex,
            chapterTarget.involvedCharacters,
            llmLongContextEnabled,
            normalizeMaxTokens(llmMaxTokens),
            effectiveActiveSkillIds,
        );
        const current = preview?.current_chapter;
        if (current?.volume_folder !== chapterTarget.volumeFolder ||
            current.chapter_id !== chapterTarget.chapterId ||
            current.chapter_filename !== chapterTarget.chapterFilename ||
            current.chapter_index !== chapterTarget.chapterIndex) {
            return null;
        }
        return preview;
    }, [projectPath, chapterTarget, llmLongContextEnabled, llmMaxTokens, effectiveActiveSkillIds]);

    const getChapterGlobalIndex = useCallback((chapterId?: string) => {
        if (!chapterId) return undefined;
        let index = 1;
        for (const volume of outline) {
            const chapters = volume.children?.filter(c => c.level === 2) || [];
            for (const chapter of chapters) {
                if (chapter.id === chapterId) return index;
                index += 1;
            }
        }
        return undefined;
    }, [outline]);

    const getTotalChaptersInBook = useCallback(() => {
        return outline.reduce((total, volume) => {
            return total + (volume.children?.filter(c => c.level === 2).length || 0);
        }, 0);
    }, [outline]);

    const getQualityTargetWords = useCallback(() => {
        const draftTarget = Number(contractDraft.targetWords);
        const target = Number.isFinite(draftTarget) && draftTarget > 0
            ? draftTarget
            : contextPreview?.chapter_contract?.target_words;
        return typeof target === 'number' && Number.isFinite(target) && target > 0 ? target : undefined;
    }, [contextPreview, contractDraft.targetWords]);

    const getQualityContext = useCallback((preview: ChapterContextPreview | null): QualityContext => {
        const aiFlavorTerms = splitConfigLines(qualityRuleConfig.aiFlavorTerms);
        const bridge = preview?.opening_bridge?.available
            ? preview.opening_bridge.previous_tail_excerpt
            : undefined;
        const draftBeats = splitRequiredBeatLines(contractDraft.requiredBeats);
        const beats = (contextPreview ? draftBeats : (preview?.chapter_contract?.required_beats || []))
            .map(beat => String(beat).trim())
            .filter(Boolean);
        return {
            opening_bridge_excerpt: bridge,
            required_beats: beats.length > 0 ? beats : undefined,
            character_states: preview?.characters,
            plot_threads: [...(preview?.closed_plot_threads || []), ...(preview?.active_plot_threads || [])],
            timelines: preview?.timelines,
            rule_config: {
                ai_flavor_check_enabled: qualityRuleConfig.aiFlavorCheckEnabled,
                ai_flavor_terms: aiFlavorTerms,
                forbidden_terms: splitConfigLines(qualityRuleConfig.forbiddenTerms),
                blocked_rule_codes: splitConfigLines(qualityRuleConfig.blockedRuleCodes),
                warning_rule_codes: splitConfigLines(qualityRuleConfig.warningRuleCodes),
                min_target_ratio: qualityRuleConfig.minTargetRatio,
                short_output_block_chars: qualityRuleConfig.shortOutputBlockChars,
                short_output_warn_chars: qualityRuleConfig.shortOutputWarnChars,
            },
        };
    }, [contextPreview, contractDraft.requiredBeats, qualityRuleConfig]);

    const buildQualityDebugPayload = useCallback((report: QualityReport) => ({
        writing_prompt_version: WRITING_PROMPT_VERSION,
        chapter: selectedChapter ? {
            volume_title: selectedChapter.volTitle,
            chapter_title: selectedChapter.node.title,
            chapter_index: getSelectedChapterIndex(),
        } : null,
        context_pack: contextPreview ? {
            version: contextPreview.context_pack_version,
            hash: contextPreview.budget?.hash,
            estimated_tokens: contextPreview.budget?.estimated_tokens,
        } : null,
        report,
    }), [contextPreview, getSelectedChapterIndex, selectedChapter]);

    const buildAiQualityDebugPayload = useCallback((report: AiQualityReviewReport) => ({
        writing_prompt_version: WRITING_PROMPT_VERSION,
        chapter: selectedChapter ? {
            volume_title: selectedChapter.volTitle,
            chapter_title: selectedChapter.node.title,
            chapter_index: getSelectedChapterIndex(),
        } : null,
        context_pack: contextPreview ? {
            version: contextPreview.context_pack_version,
            hash: contextPreview.budget?.hash,
            estimated_tokens: contextPreview.budget?.estimated_tokens,
        } : null,
        local_quality: qualityReport,
        ai_review: report,
    }), [contextPreview, getSelectedChapterIndex, qualityReport, selectedChapter]);

    const resetContractDraftFromPreview = useCallback((preview: ChapterContextPreview) => {
        setContractDraft(contractFields(preview));
        setIsContractConfirmed(false);
        setConfirmedContextSignature(null);
        setConfirmedContractAt(null);
        setContextPreviewStale(false);
    }, []);

    const updateContractDraft = useCallback((patch: Partial<typeof contractDraft>) => {
        chapterRevision.current += 1;
        setContractDraft(prev => ({ ...prev, ...patch }));
        setIsContractConfirmed(false);
        setConfirmedContextSignature(null);
        setConfirmedContractAt(null);
    }, []);

    const buildConfirmedContextPack = useCallback((): ChapterContextPreview | null => {
        if (!contextPreview) return null;
        const targetWords = Number(contractDraft.targetWords);
        return {
            ...contextPreview,
            chapter_contract: {
                ...(contextPreview.chapter_contract || {}),
                target_words: Number.isFinite(targetWords) && targetWords > 0
                    ? targetWords
                    : contextPreview.chapter_contract?.target_words,
                scene_function: contractDraft.sceneFunction.trim(),
                emotional_target: contractDraft.emotionalTarget.trim(),
                required_beats: splitRequiredBeatLines(contractDraft.requiredBeats),
                forbidden_moves: splitDraftLines(contractDraft.forbiddenMoves),
                ending_hook: contractDraft.endingHook.trim(),
            },
            source_refs: {
                ...(contextPreview.source_refs || {}),
                writing_prompt_version: WRITING_PROMPT_VERSION,
                contract_confirmed_at: confirmedContractAt || new Date().toISOString(),
            },
        };
    }, [contextPreview, contractDraft, confirmedContractAt]);

    const buildContextConfirmationSignature = useCallback((preview: ChapterContextPreview | null = contextPreview) => {
        if (!preview || !selectedChapter || !chapterTarget) return '';
        return JSON.stringify({
            project: projectPath,
            chapter_id: selectedChapter.chapId,
            volume_id: selectedChapter.volId,
            chapter_index: chapterTarget.chapterIndex,
            context_hash: preview.budget?.hash || '',
            context_version: preview.context_pack_version,
            prompt_version: WRITING_PROMPT_VERSION,
            long_context: llmLongContextEnabled,
            max_output_tokens: normalizeMaxTokens(llmMaxTokens),
            active_skill_ids: activeSkillSignature,
        });
    }, [activeSkillSignature, chapterTarget, contextPreview, llmLongContextEnabled, llmMaxTokens, projectPath, selectedChapter]);

    const isCurrentContractConfirmed = Boolean(
        isContractConfirmed
        && confirmedContextSignature
        && confirmedContextSignature === buildContextConfirmationSignature()
    );

    const handleConfirmContract = useCallback(() => {
        const signature = buildContextConfirmationSignature();
        if (!signature) {
            showToast('请先刷新上下文预览，再确认本章契约', 'warning');
            return;
        }
        setConfirmedContractAt(new Date().toISOString());
        setConfirmedContextSignature(signature);
        setIsContractConfirmed(true);
        setContextPreviewStale(false);
        showToast('本章契约已确认，生成时将作为最高上下文写入请求', 'success');
    }, [buildContextConfirmationSignature]);

    const handleCopyContextPreview = useCallback(async () => {
        const pack = buildConfirmedContextPack();
        if (!pack) return;
        await navigator.clipboard.writeText(JSON.stringify(pack, null, 2));
        showToast('已复制确认后的上下文包 JSON', 'success');
    }, [buildConfirmedContextPack]);

    const checkStateDeltaSyncForChapter = useCallback(async (
        volumeTitle: string,
        chapterTitle: string,
        nextContent?: string
    ) => {
        if (!projectPath) return null;
        const revision = contentRevision.current;
        setIsCheckingStateDeltaSync(true);
        try {
            const status = await checkStateDeltaSync(
                projectPath,
                volumeTitle,
                chapterTitle,
                nextContent ?? content
            );
            if (revision === contentRevision.current) setStateDeltaSyncStatus(status);
            return status;
        } finally {
            setIsCheckingStateDeltaSync(false);
        }
    }, [content, projectPath]);

    const refreshStateDeltaSync = useCallback(async (nextContent?: string) => {
        if (!selectedChapter) return null;
        return checkStateDeltaSyncForChapter(
            selectedChapter.volTitle,
            selectedChapter.node.title,
            nextContent
        );
    }, [checkStateDeltaSyncForChapter, selectedChapter]);

    const handleCopyQualityReport = useCallback(async () => {
        if (!qualityReport) return;
        await navigator.clipboard.writeText(JSON.stringify(buildQualityDebugPayload(qualityReport), null, 2));
        showToast('已复制质检报告', 'success');
    }, [buildQualityDebugPayload, qualityReport]);

    const handleAddQualityReportToDebug = useCallback(() => {
        if (!qualityReport) return;
        addLlmDebugLog({
            id: `quality-${Date.now()}-${Math.random().toString(36).slice(2)}`,
            timestamp: new Date().toISOString(),
            label: 'write_quality',
            phase: 'quality_report',
            method: 'LOCAL',
            url: 'check_write_quality',
            status: null,
            duration_ms: null,
            detail: buildQualityDebugPayload(qualityReport),
        });
        showToast('质检报告已加入调试日志', 'success');
    }, [addLlmDebugLog, buildQualityDebugPayload, qualityReport]);

    const handleCopyAiQualityReport = useCallback(async () => {
        if (!aiQualityReport) return;
        await navigator.clipboard.writeText(JSON.stringify(buildAiQualityDebugPayload(aiQualityReport), null, 2));
        showToast('已复制 AI 复检报告', 'success');
    }, [aiQualityReport, buildAiQualityDebugPayload]);

    const handleAddAiQualityReportToDebug = useCallback(() => {
        if (!aiQualityReport) return;
        addLlmDebugLog({
            id: `ai-quality-${Date.now()}-${Math.random().toString(36).slice(2)}`,
            timestamp: new Date().toISOString(),
            label: 'ai_write_quality_review',
            phase: 'quality_review_report',
            method: 'POST',
            url: 'ai_review_write_quality',
            status: null,
            duration_ms: null,
            detail: buildAiQualityDebugPayload(aiQualityReport),
        });
        showToast('AI 复检报告已加入调试日志', 'success');
    }, [addLlmDebugLog, aiQualityReport, buildAiQualityDebugPayload]);

    const handlePreviewStateDelta = useCallback(async () => {
        if (!projectPath || !selectedChapter || !content.trim()) return;
        const revision = contentRevision.current;
        setIsPreviewingStateDelta(true);
        setStateDeltaError('');
        try {
            const report = await previewStateDelta(
                projectPath,
                content,
                selectedChapter.volTitle,
                selectedChapter.node.title,
                fallbackEndpoint,
                llmApiKey || '',
                llmModel || fallbackModel,
                llmProxyEnabled,
                llmProxyUrl,
                llmDebugEnabled,
                normalizeMaxTokens(llmMaxTokens)
            );
            if (revision !== contentRevision.current) return;
            if (!report || report.chapter_ref !== selectedChapter.volTitle + ' - ' + selectedChapter.node.title) {
                setStateDeltaReport(null);
                setSelectedStateDeltaIndices([]);
                setStateDeltaApplyReport(null);
                setStateDeltaError('状态变化候选生成失败');
                return;
            }
            setStateDeltaReport(report);
            void refreshStateDeltaSync();
            setStateDeltaRollbackReport(null);
            setSelectedStateDeltaIndices(report.candidates
                .map((candidate, index) => candidate.validation_status === 'blocked' ? -1 : index)
                .filter(index => index >= 0));
            setStateDeltaApplyReport(null);
            setRightPanelMode('memory');
            showToast(`已生成 ${report.candidates.length} 条候选状态变化`, 'success');
        } catch (error) {
            if (revision !== contentRevision.current) return;
            setStateDeltaReport(null);
            setSelectedStateDeltaIndices([]);
            setStateDeltaApplyReport(null);
            setStateDeltaError(String(error));
        } finally {
            setIsPreviewingStateDelta(false);
        }
    }, [content, fallbackEndpoint, fallbackModel, llmApiKey, llmDebugEnabled, llmMaxTokens, llmModel, llmProxyEnabled, llmProxyUrl, projectPath, refreshStateDeltaSync, selectedChapter]);

    const runQualityCheck = useCallback(async (options?: {
        content?: string;
        rawContent?: string;
        expectStoryTags?: boolean;
        finishReason?: string;
        notify?: boolean;
    }) => {
        if (!selectedChapter) return null;
        const revision = contentRevision.current;
        setIsCheckingQuality(true);
        setQualityError('');
        try {
            const preview = await requestChapterContext();
            if (revision !== contentRevision.current) return null;
            if (!preview) {
                setQualityError('未能读取当前章节的历史资料，请检查章节定位后重试。');
                setIsQualityStale(true);
                return null;
            }
            const report = await checkWriteQuality(
                options?.content ?? content,
                options?.rawContent,
                getQualityTargetWords() ?? preview.chapter_contract?.target_words,
                options?.expectStoryTags ?? false,
                options?.finishReason,
                getQualityContext(preview)
            );
            if (revision !== contentRevision.current) return null;
            if (!report) {
                setQualityError('质检报告生成失败');
                return null;
            }
            setQualityReport(report);
            setIsQualityStale(false);
            setQualityCheckedAt(new Date().toLocaleTimeString());
            if (aiQualityReport) {
                setIsAiQualityStale(true);
            }
            setRightPanelMode('review');

            if (report.status === 'blocked') {
                showToast('质检发现阻断项，本章不会自动写入长期记忆', 'warning');
            }
            if (report.status !== 'blocked' && options?.notify) {
                const clean = report.status === 'pass' && !agentReviewReminder;
                showToast(clean ? '本地质检通过' : '仍有待核对项，请查看生成复核', clean ? 'success' : 'warning');
            }
            return report;
        } catch (error) {
            if (revision === contentRevision.current) setQualityError(String(error));
            return null;
        } finally {
            setIsCheckingQuality(false);
        }
    }, [agentReviewReminder, aiQualityReport, content, getQualityContext, getQualityTargetWords, requestChapterContext, selectedChapter]);

    const handleAiQualityReview = useCallback(async () => {
        if (!selectedChapter || !content.trim()) return;
        const revision = contentRevision.current;
        if (!llmApiKey.trim()) {
            showToast('请先在设置页填写 API Key，再进行 AI 复检', 'warning');
            return;
        }
        const latestLocalReport = (!qualityReport || isQualityStale)
            ? await runQualityCheck({ content, expectStoryTags: false, notify: true })
            : qualityReport;
        if (!latestLocalReport) {
            showToast('本地质检报告不可用，无法进行 AI 复检', 'error');
            return;
        }

        setIsAiReviewingQuality(true);
        setAiQualityError('');
        try {
            const preview = await requestChapterContext();
            if (revision !== contentRevision.current) return;
            if (!preview) {
                setAiQualityError('未能读取当前章节的历史资料，请检查章节定位后重试。');
                return;
            }
            const report = await aiReviewWriteQuality(
                projectPath,
                fallbackEndpoint,
                llmApiKey || '',
                llmModel || fallbackModel,
                content,
                latestLocalReport,
                getQualityContext(preview),
                llmProxyEnabled,
                llmProxyUrl,
                llmDebugEnabled,
                Math.min(normalizeMaxTokens(llmMaxTokens), 8192)
            );
            if (revision !== contentRevision.current) return;
            if (!report) {
                setAiQualityError('AI 复检失败，请查看模型调试日志或稍后重试');
                return;
            }
            const syncedLocalReport = applyAiReviewToLocalReport(latestLocalReport, report);
            const aiAdjustedRequiredBeats = syncedLocalReport.metrics.required_beats_missing < latestLocalReport.metrics.required_beats_missing;
            const aiResolvedSemanticWarnings = syncedLocalReport.issues.length < latestLocalReport.issues.length;
            if (syncedLocalReport !== latestLocalReport) {
                setQualityReport(syncedLocalReport);
                setIsQualityStale(false);
                setQualityCheckedAt(new Date().toLocaleTimeString());
            }
            setAiQualityReport(report);
            setIsAiQualityStale(false);
            setAiQualityCheckedAt(new Date().toLocaleTimeString());
            const historyEntry = createAiQualityHistoryEntry(report, latestLocalReport, content);
            setAiQualityHistory(prev => {
                const next = appendAiQualityHistory(prev, historyEntry);
                writeAiQualityHistory(aiQualityHistoryStorageKey, next);
                return next;
            });
            showToast(
                aiAdjustedRequiredBeats
                    ? 'AI 复检完成，已同步必写点语义覆盖结果'
                    : aiResolvedSemanticWarnings
                        ? 'AI 复检通过，已同步语义质检结果'
                    : report.status === 'pass' ? 'AI 复检通过' : 'AI 复检发现可优化项',
                report.status === 'pass' && !aiAdjustedRequiredBeats ? 'success' : 'warning',
            );
        } catch (error) {
            if (revision === contentRevision.current) setAiQualityError(String(error));
        } finally {
            setIsAiReviewingQuality(false);
            if (revision === contentRevision.current) setRightPanelMode('review');
        }
    }, [aiQualityHistoryStorageKey, content, fallbackEndpoint, fallbackModel, getQualityContext, isQualityStale, llmApiKey, llmDebugEnabled, llmMaxTokens, llmModel, llmProxyEnabled, llmProxyUrl, projectPath, qualityReport, requestChapterContext, runQualityCheck, selectedChapter]);

    // 内容变更处理：标记 dirty + 重置自动保存计时器
    const handleContentChange = useCallback((newContent: string) => {
        contentRevision.current += 1;
        setAgentReviewReminder('');
        setContent(newContent);
        if (newContent !== savedContentRef.current) {
            setIsDirty(true);
        }
        if (qualityReport) {
            setIsQualityStale(true);
        }
        if (aiQualityReport) {
            setIsAiQualityStale(true);
        }
        if (stateDeltaReport) {
            setStateDeltaReport(null);
        }
        setSelectedStateDeltaIndices([]);
        setStateDeltaApplyReport(null);
        setStateDeltaRollbackReport(null);
        if (stateDeltaSyncStatus?.status === 'synced') {
            setStateDeltaSyncStatus({
                ...stateDeltaSyncStatus,
                status: 'stale',
                current_hash: '',
                message: '正文已编辑，可能不同于上次确认写入长期记忆的版本。请保存后检查同步、重新抽取或回滚本章状态。',
            });
        }
        setStateDeltaError('');
        setQualityError('');
        setAiQualityError('');
        // 重置自动保存计时器
        if (autoSaveTimerRef.current) clearTimeout(autoSaveTimerRef.current);
        autoSaveTimerRef.current = setTimeout(() => {
            // 触发自动保存
            setAutoSaveStatus('saving');
        }, 30000); // 30秒无操作自动保存
    }, [aiQualityReport, qualityReport, stateDeltaReport, stateDeltaSyncStatus]);

    // 自动保存执行
    useEffect(() => {
        if (autoSaveStatus !== 'saving') return;
        if (!projectPath || !selectedChapter || !isDirty || isGenerating) {
            setAutoSaveStatus('');
            return;
        }
        const doAutoSave = async () => {
            const revision = contentRevision.current;
            try {
                const chap = selectedChapter.node;
                const volTitle = selectedChapter.volTitle;
                const filename = `${chap.title.replace(/[\\/:*?"<>|]/g, '_')}.md`;
                const volname = volTitle.replace(/[\\/:*?"<>|]/g, '_');
                const result = await saveChapter(projectPath, volname, filename, content);
                if (revision !== contentRevision.current) return;
                if (!result.success) {
                    showToast(result.error || '自动保存失败，请手动保存。', 'error');
                    setAutoSaveStatus('');
                    return;
                }
                savedContentRef.current = content;
                setIsDirty(false);
                setAutoSaveStatus('saved');
                setTimeout(() => setAutoSaveStatus(''), 3000);
                // 自动保存时也同步更新章节状态（有内容则标记已完成）
                if (content.trim().length > 0 && chap.status !== 'completed') {
                    await updateChapterStatus(chap, 'completed');
                }
            } catch {
                setAutoSaveStatus('');
            }
        };
        doAutoSave();
    }, [autoSaveStatus, projectPath, selectedChapter, content, isDirty, isGenerating]);

    // 清理计时器
    useEffect(() => {
        return () => { if (autoSaveTimerRef.current) clearTimeout(autoSaveTimerRef.current); };
    }, []);

    // 初始化加载大纲和章节列表
    useEffect(() => {
        const loadData = async () => {
            if (!projectPath) return;
            try {
                // 读取大纲
                const res = await invoke<any>('load_outline', { projectPath });
                if (res.success && res.data) {
                    const parsed: OutlineData = JSON.parse(res.data);
                    // 默认展开所有卷
                    const initVolumes = parsed.volumes.map(v => ({ ...v, isExpanded: true }));
                    setOutline(initVolumes);
                }
            } catch (err) {
                console.error("加载出错了:", err);
            }
        };
        loadData();
    }, [projectPath]);

    const reloadAvailableSkills = useCallback(async () => {
        let skills = await listSkills();
        if (projectPath && projectStyleSkillEnabled) {
            const result = await ensureProjectStyleSkill(projectPath, bookTitle || undefined);
            if (result?.skill) {
                skills = [result.skill, ...skills.filter(skill => skill.id !== result.skill.id)];
                promoteActiveSkill(result.skill.id);
                if (result.created) {
                    showToast('已创建本书独立风格 skill，并置为最高优先级', 'success');
                }
            }
        }
        setAvailableSkills(skills.filter(s => s.status === 'ready'));
    }, [bookTitle, projectPath, projectStyleSkillEnabled, promoteActiveSkill]);

    // 加载可用技能列表
    useEffect(() => {
        void reloadAvailableSkills();
    }, [reloadAvailableSkills]);

    const moveActiveSkill = useCallback((skillId: string, direction: -1 | 1) => {
        const current = [...activeSkillIds];
        const index = current.indexOf(skillId);
        const nextIndex = index + direction;
        if (index < 0 || nextIndex < 0 || nextIndex >= current.length) {
            return;
        }
        [current[index], current[nextIndex]] = [current[nextIndex], current[index]];
        setActiveSkillIds(current);
    }, [activeSkillIds, setActiveSkillIds]);

    const toggleProjectStyleSkill = useCallback(async (enabled: boolean) => {
        setProjectStyleSkillEnabled(enabled);
        if (!enabled || !projectPath) return;
        const result = await ensureProjectStyleSkill(projectPath, bookTitle || undefined);
        if (result?.skill) {
            setAvailableSkills(prev => [result.skill, ...prev.filter(skill => skill.id !== result.skill.id)]);
            promoteActiveSkill(result.skill.id);
            showToast(result.created ? '已创建本书独立风格 skill' : '已启用本书独立风格 skill', 'success');
        }
    }, [bookTitle, projectPath, promoteActiveSkill, setProjectStyleSkillEnabled]);

    // 选择章节并尝试从本地读取已有内容
    const handleSelectChapter = async (vol: OutlineNode, chap: OutlineNode) => {
        if (isGenerating || isApplyingStateDelta || isRollingBackStateDelta || isSaving) {
            showToast('当前章节仍在生成或保存，请等待完成后切换。', 'warning');
            return;
        }
        // 未保存变更提醒
        if (isDirty && selectedChapter) {
            const confirmed = await appConfirm({
                title: '切换章节',
                message: '当前章节有未保存的修改，确定要切换吗？',
                details: ['切换后未保存内容不会自动写入章节文件。'],
                variant: 'warning',
                confirmText: '继续切换',
            });
            if (!confirmed) return;
        }
        chapterRevision.current += 1;
        const revision = ++contentRevision.current;
        if (autoSaveTimerRef.current) clearTimeout(autoSaveTimerRef.current);
        setAutoSaveStatus('');
        setContent('');
        setAgentActions([]);
        setAgentReviewReminder('');
        savedContentRef.current = '';
        setSelectedChapter({ volId: vol.id, chapId: chap.id, node: chap, volTitle: vol.title });
        setLocalKeyEvents(chap.key_events?.join('\n') || '');
        setLocalCustomReqs(chap.custom_requirements || '');
        setContextPreview(null);
        setContextPreviewError('');
        setContextPreviewStale(false);
        setIsContractConfirmed(false);
        setConfirmedContextSignature(null);
        setConfirmedContractAt(null);
        setContractDraft({
            targetWords: '',
            sceneFunction: '',
            emotionalTarget: '',
            requiredBeats: '',
            forbiddenMoves: '',
            endingHook: '',
        });
        setQualityReport(null);
        setQualityError('');
        setIsQualityStale(false);
        setQualityCheckedAt('');
        setAiQualityReport(null);
        setAiQualityError('');
        setIsAiQualityStale(false);
        setAiQualityCheckedAt('');
        setAiQualityHistory([]);
        setIsAiReviewingQuality(false);
        setStateDeltaReport(null);
        setStateDeltaError('');
        setStateDeltaApplyReport(null);
        setSelectedStateDeltaIndices([]);
        setStateDeltaSyncStatus(null);
        setStateDeltaRollbackReport(null);
        setIsDirty(false);
        if (isMobile) {
            setIsLeftSidebarOpen(false);
        }
        if (!projectPath) return;

        try {
            const filename = chapterFilename(chap.title);
            const volname = vol.title.replace(/[\\/:*?"<>|]/g, '_');

            const res = await invoke<any>('read_chapter', {
                projectPath,
                volume: volname,
                filename: filename
            });

            if (revision !== contentRevision.current) return;
            if (res.success && res.data) {
                setContent(res.data);
                savedContentRef.current = res.data;
                void checkStateDeltaSyncForChapter(vol.title, chap.title, res.data);
            } else {
                setContent('');
                savedContentRef.current = '';
                setStateDeltaSyncStatus(null);
            }
        } catch (err) {
            if (revision !== contentRevision.current) return;
            console.error('读取章节内容失败', err);
            setContent('');
            savedContentRef.current = '';
            setStateDeltaSyncStatus(null);
        }
    };

    // 从大纲编辑器跳转时，自动选中待定章节
    useEffect(() => {
        if (!pendingChapterId || outline.length === 0) return;
        for (const vol of outline) {
            const chap = vol.children?.find(c => c.id === pendingChapterId);
            if (chap) {
                handleSelectChapter(vol, chap);
                break;
            }
        }
        setPendingChapterId(null);
    }, [pendingChapterId, outline]);

    const handleSave = async () => {
        if (!projectPath || !selectedChapter) return;
        const revision = contentRevision.current;

        // 手动保存时，清除自动保存计时器，避免重复保存
        if (autoSaveTimerRef.current) {
            clearTimeout(autoSaveTimerRef.current);
            autoSaveTimerRef.current = null;
        }
        setAutoSaveStatus('');

        setIsSaving(true);
        try {
            const chap = selectedChapter.node;
            const volTitle = selectedChapter.volTitle;
            const filename = `${chap.title.replace(/[\\/:*?"<>|]/g, '_')}.md`;
            const volname = volTitle.replace(/[\\/:*?"<>|]/g, '_');
            const latestQuality = (!qualityReport || isQualityStale)
                ? await runQualityCheck({ content, expectStoryTags: false })
                : qualityReport;
            const activeAiQualityReport = aiQualityReport && !isAiQualityStale ? aiQualityReport : null;
            const effectiveQuality = latestQuality && activeAiQualityReport
                ? applyAiReviewToLocalReport(latestQuality, activeAiQualityReport)
                : latestQuality;
            if (effectiveQuality && effectiveQuality !== latestQuality) {
                setQualityReport(effectiveQuality);
                setIsQualityStale(false);
                setQualityCheckedAt(new Date().toLocaleTimeString());
            }
            const latestCombinedStatus = mergeQualityStatus(
                effectiveQuality?.status,
                activeAiQualityReport?.status,
                false,
            );
            const canUpdateMemory = latestCombinedStatus === 'pass';

            if (revision !== contentRevision.current) return;
            const result = await saveChapter(projectPath, volname, filename, content);
            if (revision !== contentRevision.current) return;
            if (!result.success) {
                showToast(result.error || '章节保存失败，请重试。', 'error');
                return;
            }

            savedContentRef.current = content;
            setIsDirty(false);
            void refreshStateDeltaSync(content);
            showToast(
                canUpdateMemory
                    ? '章节已保存，请预览并确认状态变化后写入长期记忆'
                    : '章节已保存，但质检/AI复检仍有问题，已跳过长期记忆更新',
                canUpdateMemory ? 'success' : 'warning'
            );

            // 更新大纲中章节状态为"已完成"
            await updateChapterStatus(chap, 'completed');

            if (!canUpdateMemory) {
                return;
            }

            if (projectStyleSkillEnabled && projectStyleSkillAutoUpdate) {
                const sampleResult = await appendProjectStyleSample(
                    projectPath,
                    bookTitle || undefined,
                    chap.title,
                    getSelectedChapterIndex(),
                    content
                );
                if (sampleResult?.created) {
                    await reloadAvailableSkills();
                    showToast('本章风格有新增变化，已沉淀为本书风格样本', 'success');
                } else if (sampleResult?.reason === 'similar_style') {
                    showToast('本章风格与本书 skill 基本一致，已跳过重复沉淀', 'success');
                } else if (sampleResult?.reason === 'duplicate') {
                    showToast('本章风格样本已存在，未重复沉淀', 'success');
                }
            }

            if (!stateDeltaReport) {
                showToast('长期记忆未自动更新：请先在右侧生成状态变化候选，再确认写入', 'warning');
            }

        } catch (err) {
            console.error('保存或提取知识失败:', err);
        } finally {
            setIsSaving(false);
        }
    };

    const toggleStateDeltaSelection = useCallback((index: number) => {
        setSelectedStateDeltaIndices(prev =>
            prev.includes(index)
                ? prev.filter(item => item !== index)
                : [...prev, index].sort((a, b) => a - b)
        );
    }, []);

    const handleApplyStateDelta = useCallback(async () => {
        if (!projectPath || !stateDeltaReport) return;
        const revision = contentRevision.current;
        if (savedContentRef.current !== content) {
            showToast('请先保存当前正文，再确认写入长期记忆。', 'warning');
            return;
        }
        if (selectedStateDeltaIndices.length === 0) {
            showToast('请先选择要写入的状态变化候选', 'warning');
            return;
        }
        setIsApplyingStateDelta(true);
        setStateDeltaError('');
        try {
            const report = await applyStateDelta(projectPath, stateDeltaReport, selectedStateDeltaIndices);
            if (revision !== contentRevision.current) return;
            if (!report) {
                setStateDeltaError('状态变化写入失败');
                showToast('状态变化写入失败', 'error');
                return;
            }
            setStateDeltaApplyReport(report);
            setStateDeltaRollbackReport(null);
            setSelectedStateDeltaIndices([]);
            // The sync record carries the cumulative count for this revision.
            // The current batch may only contain already confirmed changes.
            await refreshStateDeltaSync();
            if (revision !== contentRevision.current) return;
            if (report.applied_count > 0) {
                showToast(`已写入 ${report.applied_count} 条状态变化，新增 ${report.created_count}，更新 ${report.updated_count}`, 'success');
            } else if (report.skipped.filter(item => item.action === 'already_applied').length === report.requested_count) {
                showToast('所选变化已确认，本次已跳过重复项。', 'success');
            } else {
                showToast('没有可写入的状态变化，请检查候选校验结果', 'warning');
            }
        } catch (error) {
            if (revision === contentRevision.current) setStateDeltaError(String(error));
        } finally {
            setIsApplyingStateDelta(false);
        }
    }, [content, projectPath, refreshStateDeltaSync, selectedStateDeltaIndices, stateDeltaReport]);

    const handleRollbackStateDelta = useCallback(async () => {
        if (!projectPath || !selectedChapter) return;
        const confirmed = await appConfirm({
            title: '回滚长期记忆状态',
            message: '确认回滚本章已写入的长期记忆状态吗？',
            details: ['适合在你已经回滚正文后使用。', '回滚后可重新预览并确认状态变化。'],
            variant: 'warning',
            confirmText: '确认回滚',
        });
        if (!confirmed) return;
        setIsRollingBackStateDelta(true);
        setStateDeltaError('');
        try {
            const report = await rollbackStateDeltaForChapter(
                projectPath,
                selectedChapter.volTitle,
                selectedChapter.node.title
            );
            if (!report) {
                setStateDeltaError('状态回滚失败');
                showToast('状态回滚失败', 'error');
                return;
            }
            setStateDeltaRollbackReport(report);
            setStateDeltaApplyReport(null);
            setStateDeltaReport(null);
            setSelectedStateDeltaIndices([]);
            setStateDeltaSyncStatus({
                version: 1,
                chapter_ref: report.chapter_ref,
                status: 'none',
                current_hash: '',
                applied_count: 0,
                message: report.warnings[0] || '本章状态记录已回滚，可重新预览并确认写入。',
            });
            showToast(
                `已回滚本章状态：删除 ${report.removed_knowledge_entries}，更新 ${report.updated_knowledge_entries}`,
                'success'
            );
        } catch (error) {
            setStateDeltaError(String(error));
        } finally {
            setIsRollingBackStateDelta(false);
        }
    }, [projectPath, selectedChapter]);

    // 切换左侧目录树的展开/折叠
    const toggleNode = (nodeId: string) => {
        const toggleRecursive = (nodes: OutlineNode[]): OutlineNode[] => {
            return nodes.map(n => {
                if (n.id === nodeId) {
                    return { ...n, isExpanded: !n.isExpanded };
                }
                if (n.children) {
                    return { ...n, children: toggleRecursive(n.children) };
                }
                return n;
            });
        };
        setOutline(toggleRecursive(outline));
    };

    const [isGeneratingSummary, setIsGeneratingSummary] = useState(false);
    const generationBusy = isGenerating || isCheckingQuality || isAiReviewingQuality
        || isLoadingContextPreview || isSaving || isApplyingStateDelta || isRollingBackStateDelta
        || isGeneratingSummary || isPreviewingStateDelta || autoSaveStatus === 'saving';

    const handlePreviewContext = useCallback(async () => {
        if (!projectPath || !selectedChapter) return false;
        const revision = chapterRevision.current;
        setIsLoadingContextPreview(true);
        setContextPreviewError('');
        try {
            const preview = await requestChapterContext();
            if (revision !== chapterRevision.current) return false;
            if (!preview) {
                setContextPreview(null);
                setContextPreviewError('上下文预览生成失败');
                return false;
            }
            setContextPreview(preview);
            resetContractDraftFromPreview(preview);
            setRightPanelMode('review');
            return true;
        } catch (error) {
            if (revision !== chapterRevision.current) return false;
            setContextPreview(null);
            setContextPreviewError(String(error));
            return false;
        } finally {
            setIsLoadingContextPreview(false);
        }
    }, [projectPath, selectedChapter, requestChapterContext, resetContractDraftFromPreview]);

    const handleGenerateArcSummary = async () => {
        if (!selectedChapter || !projectPath) return;
        const currentVol = outline.find(v => v.id === selectedChapter.volId);
        if (!currentVol) return;
        const chaptersInVol = currentVol.children?.filter(c => c.level === 2) || [];
        const totalChaps = chaptersInVol.length;
        if (totalChaps === 0) {
            await appAlert({ title: '无法生成弧摘要', message: '当前卷没有章节。', variant: 'warning' });
            return;
        }

        // 计算智能分段：以当前章往前 5 章为一个弧
        const currentIdx = chaptersInVol.findIndex(c => c.id === selectedChapter.chapId) + 1;
        const arcEnd = currentIdx;
        const arcStart = Math.max(1, arcEnd - 4);

        const volDir = currentVol.title;

        const confirmed = await appConfirm({
            title: '生成弧摘要',
            message: `将为「${volDir}」的第 ${arcStart}~${arcEnd} 章生成弧摘要，继续？`,
            details: ['弧摘要会写入层级索引，用于后续 Agent 写作检索。'],
            variant: 'info',
            confirmText: '开始生成',
        });
        if (!confirmed) return;

        setIsGeneratingSummary(true);
        setAgentActions([]);

        let stopProgress: (() => void) | undefined;
        try {
            stopProgress = await listen<string>('kb-extract-progress', event => {
                setAgentActions(prev => [...prev, event.payload]);
            });
            const result = await invoke<{ success: boolean; error?: string }>('generate_tiered_summary', {
                projectPath,
                volume: volDir,
                tier: 1,
                startChapter: arcStart,
                endChapter: arcEnd,
                subSummaryIds: [],
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey || '',
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
            });

            if (!result?.success) throw new Error(result?.error || '后端未返回有效结果。');
            await appAlert({ title: '弧摘要已生成', message: '已存入层级索引。', variant: 'success' });
        } catch (err) {
            console.error('弧摘要生成失败', err);
            await appAlert({ title: '弧摘要生成失败', message: String(err), variant: 'error' });
        } finally {
            stopProgress?.();
            setIsGeneratingSummary(false);
        }
    };

    const ensureGenerationContextReady = async () => {
        if (!selectedChapter || !projectPath) return;

        if (!contextPreview) {
            setRightPanelMode('review');
            if (await handlePreviewContext()) {
                showToast('已生成上下文预览，请确认本章契约后再开始生成', 'warning');
            }
            return null;
        }

        if (!isCurrentContractConfirmed) {
            setRightPanelMode('review');
            showToast('请先确认本章契约，避免模型读取未确认的上下文', 'warning');
            return null;
        }

        const chapter = chapterRevision.current;
        const revision = contentRevision.current;
        setIsLoadingContextPreview(true);
        try {
            const latest = await requestChapterContext();
            if (chapter !== chapterRevision.current || revision !== contentRevision.current) return null;
            if (!latest?.budget?.hash) {
                setContextPreviewError('无法核对前文，请刷新上下文预览后重试。');
                setRightPanelMode('review');
                return null;
            }
            setContextPreviewError('');
            if (buildContextConfirmationSignature(latest) !== confirmedContextSignature) {
                const prior = contractFields(contextPreview);
                const refreshed = contractFields(latest);
                // Refresh defaults, preserving changes made by the author.
                for (const key of Object.keys(prior) as Array<keyof typeof prior>) {
                    if (contractDraft[key] !== prior[key]) refreshed[key] = contractDraft[key];
                }
                setContextPreview(latest);
                setContractDraft(refreshed);
                setIsContractConfirmed(false);
                setConfirmedContextSignature(null);
                setConfirmedContractAt(null);
                setContextPreviewStale(true);
                setIsQualityStale(true);
                setIsAiQualityStale(true);
                setRightPanelMode('review');
                showToast('前情或章节资料有变化，已更新预览，请复核并重新确认契约。', 'warning');
                return null;
            }
            return latest;
        } finally {
            setIsLoadingContextPreview(false);
        }
    };

    const runChapterAgentGeneration = async (options: {
        prompt: string;
        systemPrompt: string;
        confirmedContextPack: ReturnType<typeof buildChapterConfirmation>;
        mode: 'write' | 'quality-repair';
    }) => {
        if (!selectedChapter || !projectPath || !chapterTarget || activeGenerationIdRef.current) return;

        // Do not change chapter status or the confirmed context hash before
        // the run completes. An interrupted run must be resumable as-is.
        const revision = ++contentRevision.current;
        if (autoSaveTimerRef.current) clearTimeout(autoSaveTimerRef.current);
        setAutoSaveStatus('');
        setIsGenerating(true);
        setStoryPreview('');
        shouldFollowGenerationRef.current = true;
        setGenerationMode(options.mode);
        setAgentActions([]);
        setQualityError('');
        const generationId = createAgentGenerationId();
        activeGenerationIdRef.current = generationId;
        setIsCancellingGeneration(false);
        setIsAgentRunStarted(false);

        const unlisteners: Array<() => void> = [];
        const cleanupListeners = () => {
            while (unlisteners.length > 0) {
                const unlisten = unlisteners.pop();
                try {
                    unlisten?.();
                } catch (error) {
                    console.warn('清理生成监听器失败', error);
                }
            }
        };

        try {
            // 注册运行级事件监听器，避免同一应用内其他生成任务串流到当前章节。
            let stopped = false;
            let reviewReminder = '';
            let storyAccepted = false;
            let lastEventSequence = 0;
            let streamed = '';
            const previewToken = (token: string) => {
                streamed += token;
                const open = streamed.indexOf('<story>');
                if (open < 0) return;
                const body = streamed.slice(open + '<story>'.length).split('</story>')[0];
                const tagStart = body.lastIndexOf('<');
                const partialClose = tagStart >= 0 && '</story>'.startsWith(body.slice(tagStart));
                setStoryPreview(partialClose ? body.slice(0, tagStart) : body);
            };

            const unlistenRun = await listen<AgentRunEvent>('agent-run-event', (event) => {
                const runEvent = event.payload;
                if (activeGenerationIdRef.current !== generationId || runEvent.generation_id !== generationId || runEvent.sequence <= lastEventSequence) return;
                lastEventSequence = runEvent.sequence;

                if (runEvent.event_type === 'started') {
                    setIsAgentRunStarted(true);
                    return;
                }
                if (runEvent.event_type === 'action' && typeof runEvent.payload === 'string') {
                    setAgentActions(prev => [...prev, runEvent.payload as string]);
                    return;
                }
                if (runEvent.event_type === 'token' && typeof runEvent.payload === 'string') {
                    previewToken(runEvent.payload);
                    return;
                }
                if (runEvent.event_type === 'done') {
                    const status = typeof runEvent.payload === 'object' ? runEvent.payload.status : 'completed';
                    const metrics = typeof runEvent.payload === 'object' ? runEvent.payload.metrics : undefined;
                    if (metrics) {
                        const elapsed = (metrics.elapsed_ms / 1000).toFixed(1);
                        const tokens = metrics.total_tokens?.toLocaleString() ?? '未完整上报';
                        const calls = metrics.tool_results;
                        const revisionStatus = metrics.revised ? '已采用修订稿'
                            : metrics.revision_attempted ? '已复核，保留初稿' : '未自动修订';
                        const researchStatus = metrics.resumed ? '已续用查证记录' : '本次查证';
                        const review = summarizeAgentReview(metrics, semanticReview);
                        reviewReminder = review.reminder;
                        if (storyAccepted) setAgentReviewReminder(reviewReminder);
                        setAgentActions(prev => [...prev,
                            `${researchStatus} ${metrics.research_rounds} 轮，压缩上下文 ${metrics.compacted} 次，${revisionStatus}`,
                            review.summary,
                            ...(review.reminder ? [review.reminder] : []),
                            `用时 ${elapsed} 秒，工具成功 ${calls.filter(Boolean).length}/${calls.length}，Token 用量 ${tokens}`]);
                    }
                    stopped = status === 'cancelled' || status === 'failed';
                    setIsAgentRunStarted(false);
                    setIsCancellingGeneration(false);
                    cleanupListeners();
                }
            });
            unlisteners.push(unlistenRun);

            if (activeGenerationIdRef.current !== generationId) return;
            const result = await invoke<GenericResult>('agent_write', {
                autoRevise,
                semanticReview,
                resumeResearch,
                generationId,
                projectPath,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey || '',
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                ...chapterTarget,
                confirmedContextPack: JSON.stringify(options.confirmedContextPack),
                systemPrompt: options.systemPrompt,
                userPrompt: options.prompt,
                temperature: 0.8,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
                maxToolRounds: null,
                skillIds: effectiveActiveSkillIds.length > 0 ? effectiveActiveSkillIds : null
            });

            if (activeGenerationIdRef.current !== generationId || contentRevision.current !== revision) return;
            setIsAgentRunStarted(false);
            const story = completedAgentStory(result, stopped);
            if (!story) {
                const message = result.error || (stopped ? '生成已停止' : '未收到完整正文');
                setQualityError(message);
                showToast(`${message}，已保留原稿。`, 'warning');
                return;
            }

            storyAccepted = true;
            setContent(story);
            setAgentReviewReminder(reviewReminder);
            setStoryPreview('');
            setIsDirty(story !== savedContentRef.current);
            setStateDeltaReport(null);
            setStateDeltaApplyReport(null);
            setStateDeltaRollbackReport(null);
            setStateDeltaSyncStatus(null);
            setSelectedStateDeltaIndices([]);
            setQualityReport(null);
            setIsQualityStale(false);
            setQualityCheckedAt('');
            setAiQualityReport(null);
            setAiQualityError('');
            setIsAiQualityStale(false);
            setAiQualityCheckedAt('');

            await runQualityCheck({
                content: story,
                rawContent: result.data,
                expectStoryTags: true,
                finishReason: 'ok',
            });
            if (story !== savedContentRef.current && activeGenerationIdRef.current === generationId) {
                await updateChapterStatus(selectedChapter.node, 'in_progress');
            }
        } catch (err) {
            if (activeGenerationIdRef.current !== generationId) return;
            setQualityError(String(err));
            showToast('生成失败，已保留原稿。', 'error');
        } finally {
            cleanupListeners();
            setStoryPreview('');
            activeGenerationIdRef.current = null;
            setIsAgentRunStarted(false);
            setIsCancellingGeneration(false);
            setIsGenerating(false);
        }
    };

    const cancelCurrentGeneration = async () => {
        const generationId = activeGenerationIdRef.current;
        if (!generationId || !isAgentRunStarted || isCancellingGeneration) return;
        setIsCancellingGeneration(true);
        const cancelled = await cancelAgentWrite(generationId);
        if (!cancelled && activeGenerationIdRef.current === generationId) {
            setIsCancellingGeneration(false);
            showToast('当前生成已结束或无法取消', 'warning');
        }
    };

    const buildChapterPromptParts = () => {
        if (!selectedChapter || !contextPreview || !chapterTarget) return null;
        // 展示给模型使用全书连续章号；后端上下文定位仍使用卷内章号。
        const currentVol = outline.find(v => v.id === selectedChapter.volId);
        const chaptersInVol = currentVol?.children?.filter(c => c.level === 2) || [];
        const globalChapIndex = getSelectedChapterIndex() || 1;
        const volumeChapIndex = chapterTarget.chapterIndex;
        const totalChapsInVol = chaptersInVol.length;
        const totalChapsInBook = getTotalChaptersInBook();
        const promptContextPack = buildConfirmedContextPack();
        if (!promptContextPack) return null;
        const baseInput = {
            volumeTitle: selectedChapter.volTitle,
            chapterTitle: selectedChapter.node.title,
            chapterSummary: selectedChapter.node.summary,
            volumeChapterIndex: volumeChapIndex,
            chapterIndex: globalChapIndex,
            totalChaptersInVolume: totalChapsInVol,
            totalChaptersInBook: totalChapsInBook || undefined,
            keyEventsText: localKeyEvents,
            involvedCharacters: chapterTarget.involvedCharacters,
            customRequirements: localCustomReqs,
            contextPack: promptContextPack,
        };
        return {
            baseInput,
            confirmedContextPack: buildChapterConfirmation(promptContextPack),
            promptContextPack,
        };
    };

    const handleGenerate = async () => {
        if (!selectedChapter || !projectPath) return;
        const ready = await ensureGenerationContextReady();
        if (!ready) return;

        const promptParts = buildChapterPromptParts();
        if (!promptParts) return;

        const prompt = buildWritingUserPrompt(promptParts.baseInput);
        const systemPrompt = buildWritingSystemPrompt({
            contextPack: promptParts.promptContextPack,
            activeSkillIds: effectiveActiveSkillIds,
            availableSkills,
        });

        await runChapterAgentGeneration({
            prompt,
            systemPrompt,
            confirmedContextPack: promptParts.confirmedContextPack,
            mode: 'write',
        });
    };

    const handleRepairFromQuality = async () => {
        if (!selectedChapter || !projectPath || !content.trim()) return;
        const ready = await ensureGenerationContextReady();
        if (!ready) return;

        const latestQuality = (!qualityReport || isQualityStale)
            ? await runQualityCheck({ content, expectStoryTags: false, notify: true })
            : qualityReport;
        if (!latestQuality) {
            showToast('质检报告不可用，无法按质检修复', 'error');
            return;
        }
        const activeAiReview = aiQualityReport && !isAiQualityStale ? aiQualityReport : null;
        const combinedStatus = mergeQualityStatus(latestQuality.status, activeAiReview?.status, false);
        const repairAiReviewHistory = getRepairAiQualityHistory(aiQualityHistory, activeAiReview, content);
        const hasHistoricalRepairIssues = repairAiReviewHistory.length > 0;
        if (combinedStatus === 'pass' && latestQuality.issues.length === 0 && (!activeAiReview || activeAiReview.issues.length === 0) && !hasHistoricalRepairIssues) {
            if (agentReviewReminder) {
                showToast('生成时仍有待核对项，请查看提示或运行 AI 复检', 'warning');
            } else {
                showToast('当前质检通过，无需按质检修复', 'success');
            }
            return;
        }

        const promptParts = buildChapterPromptParts();
        if (!promptParts) return;

        const prompt = buildQualityRevisionUserPrompt({
            ...promptParts.baseInput,
            currentDraft: content,
            qualityStatus: latestQuality.status,
            qualityIssues: latestQuality.issues,
            qualityMetrics: latestQuality.metrics,
            aiReview: activeAiReview,
            aiReviewHistory: repairAiReviewHistory,
        });
        const systemPrompt = buildWritingSystemPrompt({
            contextPack: promptParts.promptContextPack,
            activeSkillIds: effectiveActiveSkillIds,
            availableSkills,
        });

        await runChapterAgentGeneration({
            prompt,
            systemPrompt,
            confirmedContextPack: promptParts.confirmedContextPack,
            mode: 'quality-repair',
        });
    };

    const hasStaleAiQualityReport = Boolean(aiQualityReport && isAiQualityStale);
    const combinedQualityStatus = mergeQualityStatus(qualityReport?.status, aiQualityReport?.status, isAiQualityStale);
    const qualityHasActiveAiIssues = Boolean(aiQualityReport && !isAiQualityStale && (aiQualityReport.status !== 'pass' || aiQualityReport.issues.length > 0));
    const activeAiQualityReportForHistory = aiQualityReport && !isAiQualityStale ? aiQualityReport : null;
    const repairAiQualityHistoryPreview = useMemo(
        () => getRepairAiQualityHistory(aiQualityHistory, activeAiQualityReportForHistory, content),
        [activeAiQualityReportForHistory, aiQualityHistory, content],
    );
    const aiQualityHistoryCount = aiQualityHistory.length;
    const repairAiQualityHistoryCount = repairAiQualityHistoryPreview.length;
    const displayQualityStatus = agentReviewReminder && combinedQualityStatus === 'pass' ? 'warning' : combinedQualityStatus;
    const qualityStatusText = displayQualityStatus === 'pass'
        ? '质检通过'
        : displayQualityStatus === 'warning'
            ? qualityHasActiveAiIssues
                ? '质检提醒 · AI复检'
                : hasStaleAiQualityReport ? '质检提醒 · AI已过期' : '质检提醒'
            : displayQualityStatus === 'blocked'
                ? '质检阻断'
                : '未质检';
    const qualityStatusClass = displayQualityStatus === 'pass'
        ? 'text-green-500 bg-green-500/10 border-green-500/20'
        : displayQualityStatus === 'warning'
            ? 'text-amber-500 bg-amber-500/10 border-amber-500/20'
            : displayQualityStatus === 'blocked'
                ? 'text-red-500 bg-red-500/10 border-red-500/20'
                : 'text-muted-foreground bg-muted/30 border-border/50';
    const qualityRequiredBeatsTotal = qualityReport?.metrics.required_beats_total || 0;
    const qualityRequiredBeatsMissing = qualityReport?.metrics.required_beats_missing || 0;
    const qualityRequiredBeatsCovered = Math.max(0, qualityRequiredBeatsTotal - qualityRequiredBeatsMissing);
    const aiRequiredBeatReview = aiQualityReport?.required_beat_review;
    const aiRequiredBeatReviewed = Boolean(aiRequiredBeatReview && aiRequiredBeatReview.total > 0 && !isAiQualityStale);
    const qualityStoryTagText = qualityReport?.metrics.story_tag_state === 'not_expected'
        ? '正文模式'
        : qualityReport?.metrics.story_tag_state === 'closed'
            ? '已闭合'
            : qualityReport?.metrics.story_tag_state === 'missing'
                ? '缺标签'
                : qualityReport?.metrics.story_tag_state || '-';
    const qualityBridgeText = qualityReport?.metrics.opening_bridge_checked
        ? '已查'
        : contextPreview?.opening_bridge?.available
            ? '未命中'
            : '无上章';
    const aiQualityStatusText = isAiQualityStale && aiQualityReport
        ? 'AI复检已过期'
        : aiQualityReport?.status === 'pass'
        ? 'AI复检通过'
        : aiQualityReport?.status === 'warning'
            ? 'AI复检提醒'
            : aiQualityReport?.status === 'blocked'
                ? 'AI复检阻断'
                : '未复检';
    const aiQualityStatusClass = isAiQualityStale && aiQualityReport
        ? 'text-muted-foreground bg-muted/30 border-border/50'
        : aiQualityReport?.status === 'pass'
        ? 'text-green-500 bg-green-500/10 border-green-500/20'
        : aiQualityReport?.status === 'warning'
            ? 'text-amber-500 bg-amber-500/10 border-amber-500/20'
            : aiQualityReport?.status === 'blocked'
                ? 'text-red-500 bg-red-500/10 border-red-500/20'
                : 'text-muted-foreground bg-muted/30 border-border/50';

    return (
        <div className={cn(
            "w-full relative",
            isMobile ? "min-h-full flex flex-col gap-3 pb-3" : "h-full flex overflow-hidden"
        )}>

            {/* 左侧边栏 - 章节列表 */}
            <AnimatePresence>
                {isLeftSidebarOpen && (
                    <motion.div
                        initial={isMobile ? { height: 0, opacity: 0 } : { width: 0, opacity: 0 }}
                        animate={isMobile ? { height: 'min(55vh, 30rem)', opacity: 1 } : { width: 260, opacity: 1 }}
                        exit={isMobile ? { height: 0, opacity: 0 } : { width: 0, opacity: 0 }}
                        transition={{ type: "spring", stiffness: 300, damping: 30 }}
                        className={cn(
                            "flex flex-col overflow-hidden shadow-lg shadow-black/5",
                            isMobile
                                ? "w-full flex-shrink-0 rounded-2xl border border-border/50 bg-background/80 backdrop-blur-sm"
                                : "h-full flex-shrink-0 border-r border-border/50 bg-background/30 backdrop-blur-sm mr-4 rounded-r-2xl"
                        )}
                    >
                        <div className="h-14 font-bold text-sm flex items-center px-4 border-b border-border/50 shrink-0">
                            <FileText className="w-4 h-4 mr-2 text-primary" />
                            章节目录
                            {isMobile && (
                                <button
                                    onClick={() => setIsLeftSidebarOpen(false)}
                                    className="ml-auto rounded-lg p-2 text-muted-foreground hover:bg-muted/50 hover:text-foreground"
                                    title="收起章节目录"
                                >
                                    <X className="w-4 h-4" />
                                </button>
                            )}
                        </div>
                        <div className="flex-1 overflow-y-auto p-2 custom-scrollbar">
                            {outline.length === 0 ? (
                                <div className="text-xs text-muted-foreground text-center mt-10">暂无大纲，请先去大纲界面生成</div>
                            ) : (
                                outline.map(vol => (
                                    <div key={vol.id} className="mb-2">
                                        <div
                                            className="flex items-center px-2 py-1.5 hover:bg-muted/50 rounded-md cursor-pointer text-sm font-medium transition-colors"
                                            onClick={() => toggleNode(vol.id)}
                                        >
                                            <span className="w-4 h-4 mr-1 flex items-center justify-center text-muted-foreground">
                                                {vol.isExpanded ? <ChevronDown className="w-3 h-3" /> : <ChevronRight className="w-3 h-3" />}
                                            </span>
                                            {vol.title}
                                        </div>
                                        <AnimatePresence>
                                            {vol.isExpanded && vol.children && (
                                                <motion.div
                                                    initial={{ height: 0, opacity: 0 }}
                                                    animate={{ height: 'auto', opacity: 1 }}
                                                    exit={{ height: 0, opacity: 0 }}
                                                    className="overflow-hidden ml-4 pl-2 border-l border-border/50 space-y-0.5 mt-1"
                                                >
                                                    {vol.children.filter(c => c.level === 2).map((chap, chapIdx) => (
                                                        <div
                                                            key={chap.id}
                                                            onClick={() => handleSelectChapter(vol, chap)}
                                                            className={`px-2 py-1.5 rounded-md text-xs cursor-pointer transition-colors flex items-center justify-between ${selectedChapter?.chapId === chap.id ? 'bg-primary/10 text-primary font-medium' : 'hover:bg-muted text-muted-foreground hover:text-foreground'}`}
                                                        >
                                                            <span className="truncate">第{getChapterGlobalIndex(chap.id) || chapIdx + 1}章 {chap.title}</span>
                                                            {chap.status === 'completed' && (
                                                                <span className="px-1 py-0.5 bg-green-500/15 text-green-500 text-[9px] font-bold rounded shrink-0 ml-1">✓</span>
                                                            )}
                                                            {chap.status === 'in_progress' && (
                                                                <span className="px-1 py-0.5 bg-blue-500/15 text-blue-500 text-[9px] font-bold rounded shrink-0 ml-1">…</span>
                                                            )}
                                                        </div>
                                                    ))}
                                                </motion.div>
                                            )}
                                        </AnimatePresence>
                                    </div>
                                ))
                            )}
                        </div>
                    </motion.div>
                )}
            </AnimatePresence>

            {/* 中央编辑器主体 */}
            <div className={cn(
                "flex flex-col transition-all duration-300 min-w-0 min-h-0",
                isMobile ? "w-full flex-none" : "flex-1",
                !isMobile && isSidebarOpen && "pr-6",
            )}>

                {/* 工具栏 */}
                <div className={cn(
                    "flex items-center justify-between gap-3 glass-panel rounded-2xl shrink-0",
                    isMobile ? "min-h-14 px-3 py-2 mb-3" : "h-14 px-4 mb-4"
                )}>
                    <div className="flex min-w-0 flex-1 items-center space-x-2 text-muted-foreground">
                        <button onClick={() => setIsLeftSidebarOpen(!isLeftSidebarOpen)} className="p-2 hover:bg-muted/50 rounded-lg transition-colors shrink-0" title="切换左边栏">
                            <AlignLeft className="w-4 h-4" />
                        </button>
                        <div className="w-px h-4 bg-border mx-1 sm:mx-2 shrink-0" />
                        <span className="min-w-0 truncate text-sm font-medium text-foreground">
                            {selectedChapter ? `${selectedChapter.volTitle} / ${selectedChapter.node.title}` : '当前未选择章节'}
                        </span>
                        <span className={cn("text-xs opacity-60 shrink-0", isMobile ? "hidden" : "ml-4")}>
                            本章: {content.replace(/\s/g, '').length} 字
                        </span>
                        {isDirty && <span className={cn("text-xs text-amber-500 font-medium shrink-0", isMobile ? "hidden" : "ml-2")}>未保存</span>}
                        {autoSaveStatus === 'saved' && <span className={cn("text-xs text-green-500 font-medium shrink-0", isMobile ? "hidden" : "ml-2")}>已自动保存（手动保存以更新知识库）</span>}
                        {autoSaveStatus === 'saving' && <span className={cn("text-xs text-primary font-medium animate-pulse shrink-0", isMobile ? "hidden" : "ml-2")}>自动保存中...</span>}
                        {qualityReport && !isMobile && (
                            <span className={`text-xs ml-2 px-2 py-0.5 rounded-md border font-medium ${qualityStatusClass}`}>
                                {qualityStatusText}{isQualityStale ? ' · 已过期' : ''}
                            </span>
                        )}
                    </div>
                    <div className="flex items-center space-x-2 shrink-0">
                        <button onClick={() => setIsSidebarOpen(!isSidebarOpen)} className="p-2 hover:bg-muted/50 rounded-lg transition-colors text-muted-foreground" title="切换右侧 AI 助手面板">
                            {isSidebarOpen ? <PanelRightClose className="w-5 h-5" /> : <PanelRightOpen className="w-5 h-5" />}
                        </button>
                        <button
                            onClick={handleSave}
                            disabled={isSaving || isGenerating || !selectedChapter}
                            className="flex items-center px-3 sm:px-4 py-2 sm:py-1.5 bg-primary/10 text-primary hover:bg-primary/20 rounded-lg transition-colors font-medium text-sm disabled:opacity-50"
                        >
                            <Check className="w-4 h-4 mr-1.5" />
                            {isSaving ? '保存中...' : '保存'}
                        </button>
                    </div>
                </div>

                {isMobile && (
                    <div className="mb-3 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                        <span className="rounded-full border border-border/50 bg-muted/30 px-2.5 py-1">
                            {content.replace(/\s/g, '').length} 字
                        </span>
                        {isDirty && <span className="rounded-full border border-amber-500/20 bg-amber-500/10 px-2.5 py-1 text-amber-500">未保存</span>}
                        {autoSaveStatus === 'saved' && <span className="rounded-full border border-green-500/20 bg-green-500/10 px-2.5 py-1 text-green-500">已自动保存</span>}
                        {autoSaveStatus === 'saving' && <span className="rounded-full border border-primary/20 bg-primary/10 px-2.5 py-1 text-primary">自动保存中</span>}
                        {qualityReport && (
                            <span className={`rounded-full border px-2.5 py-1 font-medium ${qualityStatusClass}`}>
                                {qualityStatusText}{isQualityStale ? ' · 已过期' : ''}
                            </span>
                        )}
                    </div>
                )}

                {agentReviewReminder && !isGenerating && (
                    <div role="status" className="mb-2 flex max-h-24 shrink-0 items-start gap-1.5 overflow-y-auto rounded-lg border border-amber-500/30 bg-amber-500/10 px-2.5 py-2 text-xs leading-relaxed text-amber-800 dark:text-amber-300">
                        <AlertTriangle aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" />
                        <span className="min-w-0 break-words">{agentReviewReminder}</span>
                    </div>
                )}

                {/* 沉浸式文本输入区 */}
                <div className={cn(
                    "glass-panel rounded-2xl overflow-hidden shadow-xl shadow-black/5 dark:shadow-black/20 relative min-h-0",
                    isMobile
                        ? "w-full h-[clamp(20rem,calc(100dvh_-_var(--mobile-content-top)_-_var(--mobile-content-bottom)_-_8.75rem),68svh)]"
                        : "flex-1"
                )}>
                    {!selectedChapter ? (
                        <div className="absolute inset-0 flex items-center justify-center text-muted-foreground/60 text-sm">
                            请在左侧目录列表中选择一个章节开始创作
                        </div>
                    ) : (
                        <textarea
                            ref={editorRef}
                            value={storyPreview || content}
                            readOnly={isGenerating}
                            onChange={(e) => handleContentChange(e.target.value)}
                            onScroll={handleEditorScroll}
                            onWheel={handleEditorWheel}
                            onTouchStart={handleEditorTouchStart}
                            onTouchMove={handleEditorTouchMove}
                            className={cn(
                                "w-full h-full resize-none bg-transparent focus:outline-none leading-loose font-serif text-foreground/90 custom-scrollbar overscroll-contain touch-pan-y",
                                isMobile ? "overflow-y-auto p-4 text-base" : "overflow-y-auto p-8 md:px-12 text-lg"
                            )}
                            placeholder="在此输入您的故事..."
                            spellCheck={false}
                        />
                    )}

                    {/* 实时生成动效蒙版 */}
                    <AnimatePresence>
                        {isGenerating && (
                            <motion.div
                                initial={{ opacity: 0, y: -10 }}
                                animate={{ opacity: 1, y: 0 }}
                                exit={{ opacity: 0, y: -10 }}
                                className="pointer-events-none absolute inset-x-3 top-3 z-10 flex justify-center sm:inset-x-6"
                            >
                                <div className="pointer-events-auto w-full max-w-xl rounded-2xl border border-primary/20 bg-card/90 p-3 shadow-2xl shadow-black/10 backdrop-blur-xl">
                                    <div className="flex items-start gap-3">
                                        <div className="mt-0.5 flex h-9 w-9 shrink-0 items-center justify-center rounded-xl bg-primary/10 text-primary">
                                            <RefreshCw className="h-4 w-4 animate-spin" />
                                        </div>
                                        <div className="min-w-0 flex-1">
                                            <div className="flex flex-wrap items-center gap-2">
                                                <span className="text-sm font-bold text-primary">
                                                    {generationMode === 'quality-repair'
                                                        ? 'AI 正在按质检修复'
                                                        : storyPreview ? '正在接收正文' : '本章写作中'}
                                                </span>
                                                <span className="rounded-full border border-border/60 bg-muted/40 px-2 py-0.5 text-[11px] text-muted-foreground">
                                                    {storyPreview ? '新稿' : '原稿'} {(storyPreview || content).replace(/\s/g, '').length} 字
                                                </span>
                                                <span className="rounded-full border border-primary/20 bg-primary/10 px-2 py-0.5 text-[11px] text-primary">
                                                    {autoRevise ? '可自动修订一次' : '仅质检'}
                                                </span>
                                            </div>
                                            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                                                查证、写作和质检期间保留原稿，收到完整正文后再替换。
                                            </p>
                                        </div>
                                        <button
                                            onClick={() => void cancelCurrentGeneration()}
                                            disabled={!isAgentRunStarted || isCancellingGeneration}
                                            className="flex shrink-0 items-center rounded-xl border border-destructive/20 bg-destructive/10 px-3 py-2 text-xs font-medium text-destructive transition-all hover:bg-destructive/20 disabled:cursor-not-allowed disabled:opacity-60"
                                        >
                                            <StopCircle className={cn("mr-1.5 h-3.5 w-3.5", isCancellingGeneration && "animate-pulse")} />
                                            {isCancellingGeneration ? '正在停止...' : isAgentRunStarted ? '停止' : '准备中...'}
                                        </button>
                                    </div>

                                    {/* Agent 工具调用实时日志 */}
                                    {agentActions.length > 0 && (
                                        <motion.div
                                            initial={{ opacity: 0, y: 10 }}
                                            animate={{ opacity: 1, y: 0 }}
                                            className="mt-3 max-h-28 w-full overflow-y-auto rounded-xl border border-primary/15 bg-black/70 p-3 font-mono text-xs space-y-1.5 custom-scrollbar"
                                        >
                                            {agentActions.slice(-6).map((act, idx) => (
                                                <motion.div
                                                    key={`${act}-${idx}`}
                                                    initial={{ opacity: 0, x: -10 }}
                                                    animate={{ opacity: 1, x: 0 }}
                                                    transition={{ delay: 0.05 }}
                                                    className="flex items-start"
                                                >
                                                    <span className="text-teal-400 mr-2 shrink-0">&gt;</span>
                                                    <span className="text-green-300/90 break-all">{act}</span>
                                                </motion.div>
                                            ))}
                                            <div className="text-primary/70 animate-pulse flex items-center pt-1">
                                                <span className="mr-2">_</span>
                                                等待模型继续响应...
                                            </div>
                                        </motion.div>
                                    )}
                                </div>
                            </motion.div>
                        )}
                    </AnimatePresence>

                </div>
            </div>

            {/* 右侧边栏 - AI 助手和大纲上下文 */}
            <AnimatePresence>
                {isSidebarOpen && selectedChapter && (
                    <motion.div
                        initial={isMobile ? { height: 0, opacity: 0 } : { width: 0, opacity: 0 }}
                        animate={isMobile ? { height: 'auto', opacity: 1 } : { width: 380, opacity: 1 }}
                        exit={isMobile ? { height: 0, opacity: 0 } : { width: 0, opacity: 0 }}
                        transition={{ type: "spring", stiffness: 300, damping: 30 }}
                        className={cn("flex-shrink-0 overflow-hidden", isMobile ? "w-full" : "h-full")}
                    >
                        <div className={cn(
                            "glass-panel rounded-2xl flex flex-col overflow-hidden border-primary/10 shadow-xl shadow-black/5",
                            isMobile ? "w-full max-h-[78vh]" : "h-full w-[380px]"
                        )}>
                            {/* 边栏头部标签页 */}
                            <div className="h-12 border-b border-border/50 flex flex-shrink-0 p-1 gap-1">
                                {([
                                    ['draft', '写作准备'],
                                    ['review', '生成复核'],
                                    ['memory', '长期记忆'],
                                ] as const).map(([mode, label]) => (
                                    <button
                                        key={mode}
                                        onClick={() => setRightPanelMode(mode)}
                                        className={`flex-1 rounded-lg text-xs font-medium transition-colors ${rightPanelMode === mode
                                            ? 'bg-primary/10 text-primary'
                                            : 'text-muted-foreground hover:text-foreground hover:bg-muted/40'
                                            }`}
                                    >
                                        {label}
                                    </button>
                                ))}
                                {isMobile && (
                                    <button
                                        onClick={() => setIsSidebarOpen(false)}
                                        className="rounded-lg px-2 text-muted-foreground hover:bg-muted/40 hover:text-foreground"
                                        title="收起写作助手"
                                    >
                                        <X className="w-4 h-4" />
                                    </button>
                                )}
                            </div>

                            {/* 边栏内容区 */}
                            <div className={cn("flex-1 overflow-y-auto custom-scrollbar text-sm", isMobile ? "p-4" : "p-5")}>

                                <div className={`space-y-6 ${showDraftPanel ? '' : 'hidden'}`}>
                                <div className="space-y-2">
                                    <h4 className="font-bold flex items-center text-foreground">
                                        大纲摘要
                                    </h4>
                                    <div className="p-3 rounded-xl bg-muted/30 text-muted-foreground leading-relaxed whitespace-pre-wrap">
                                        {selectedChapter.node.summary || '暂无摘要描述'}
                                    </div>
                                </div>

                                <div className="space-y-2">
                                    <h4 className="font-bold text-foreground">关键事件</h4>
                                    <textarea
                                        disabled={isGenerating || isLoadingContextPreview}
                                        value={localKeyEvents}
                                        onChange={(e) => setLocalKeyEvents(e.target.value)}
                                        className="w-full bg-muted/30 border border-border/50 rounded-lg p-3 text-sm text-foreground focus:ring-1 focus:ring-primary focus:outline-none placeholder:text-muted-foreground resize-none custom-scrollbar"
                                        rows={4}
                                        placeholder="支持对本章设定的关键事件临时补充和修改，每行一个..."
                                    />
                                    <p className="text-xs text-muted-foreground opacity-80 mt-1">这里默认加载大纲中预设的关键事件，您可在此处自由修改，作为指导 AI 写作的专属剧情点。</p>
                                </div>

                                <div className="space-y-2">
                                    <h4 className="font-bold text-foreground">自定义写作要求</h4>
                                    <textarea
                                        disabled={isGenerating || isLoadingContextPreview}
                                        value={localCustomReqs}
                                        onChange={(e) => setLocalCustomReqs(e.target.value)}
                                        className="w-full bg-muted/30 border border-border/50 rounded-lg p-3 text-sm text-foreground focus:ring-1 focus:ring-primary focus:outline-none placeholder:text-muted-foreground resize-none custom-scrollbar"
                                        rows={4}
                                        placeholder="如风格、节奏、禁忌、特殊剧情指令等，将以最高优先级注入 AI 提示词..."
                                    />
                                    <p className="text-xs text-muted-foreground opacity-80 mt-1">此处内容将作为最高优先级指令注入 AI 写作提示词，可在大纲编辑器中持久保存。</p>
                                </div>

                                <div className="space-y-2">
                                    <h4 className="font-bold text-foreground">登场人物联动</h4>
                                    {selectedChapter.node.characters_involved?.length > 0 ? (
                                        <div className="flex flex-wrap gap-2">
                                            {selectedChapter.node.characters_involved.map((char, i) => (
                                                <span key={i} className="px-2 py-1 bg-primary/10 text-primary rounded-md text-xs font-medium">
                                                    {char}
                                                </span>
                                            ))}
                                        </div>
                                    ) : (
                                        <p className="text-muted-foreground text-xs">无特定人物</p>
                                    )}
                                    <p className="text-xs text-muted-foreground opacity-60 mt-1">
                                        生成章节时，AI将自动提取并在Prompt中载入这些人物的【设定】和【背景】。
                                    </p>
                                </div>

                                <div className="space-y-2">
                                    <h4 className="font-bold text-foreground">生成选项</h4>
                                    <fieldset disabled={isGenerating || isLoadingContextPreview} className="space-y-1 rounded-xl bg-muted/30 p-3 disabled:opacity-60">
                                        <legend className="sr-only">本次写作与修复选项</legend>
                                        <label className="flex cursor-pointer items-start gap-2 py-1.5">
                                            <input type="checkbox" className="mt-0.5 h-4 w-4 shrink-0 accent-primary" checked={semanticReview} onChange={e => setSemanticReview(e.target.checked)} />
                                            <span className="text-xs font-medium">生成后语义审稿
                                                <span className="mt-0.5 block text-[11px] font-normal leading-relaxed text-muted-foreground">额外请求模型检查事实连续性和必写点覆盖，可能增加用量。审稿失败会保留未确认状态。</span>
                                            </span>
                                        </label>
                                        <label className="flex cursor-pointer items-start gap-2 py-1.5">
                                            <input type="checkbox" className="mt-0.5 h-4 w-4 shrink-0 accent-primary" checked={autoRevise} onChange={e => setAutoRevise(e.target.checked)} />
                                            <span className="text-xs font-medium">质检后自动修订
                                                <span className="mt-0.5 block text-[11px] font-normal leading-relaxed text-muted-foreground">发现问题时最多再请求一次模型，可能增加用量。</span>
                                            </span>
                                        </label>
                                        <label className="flex cursor-pointer items-start gap-2 py-1.5">
                                            <input type="checkbox" className="mt-0.5 h-4 w-4 shrink-0 accent-primary" checked={resumeResearch} onChange={e => setResumeResearch(e.target.checked)} />
                                            <span className="text-xs font-medium">续用本章查证记录
                                                <span className="mt-0.5 block text-[11px] font-normal leading-relaxed text-muted-foreground">上次中断且资料仍匹配时沿用证据，关闭后重新查证。</span>
                                            </span>
                                        </label>
                                    </fieldset>
                                </div>
                                </div>

                                <div className={`space-y-6 ${showReviewPanel ? '' : 'hidden'}`}>
                                <div className="space-y-2 pt-4 border-t border-border/50">
                                    <div className="flex items-center justify-between gap-2">
                                        <h4 className="font-bold text-foreground text-xs">上下文预览</h4>
                                        <div className="flex items-center gap-1">
                                            <button
                                                onClick={handleCopyContextPreview}
                                                disabled={!contextPreview}
                                                className="p-1.5 bg-muted/40 text-muted-foreground rounded-md hover:text-foreground hover:bg-muted transition-colors disabled:opacity-40"
                                                title="复制确认后的上下文包 JSON"
                                            >
                                                <Copy className="w-3 h-3" />
                                            </button>
                                            <button
                                                onClick={handlePreviewContext}
                                                disabled={isGenerating || isLoadingContextPreview}
                                                className="flex items-center px-2 py-1 bg-primary/10 text-primary rounded-md hover:bg-primary/20 transition-colors text-[11px] font-medium disabled:opacity-50"
                                            >
                                                <RefreshCw className={`w-3 h-3 mr-1 ${isLoadingContextPreview ? 'animate-spin' : ''}`} />
                                                刷新
                                            </button>
                                        </div>
                                    </div>
                                    {contextPreviewError && (
                                        <div className="text-xs text-red-400 bg-red-500/10 border border-red-500/20 rounded-lg p-2">
                                            {contextPreviewError}
                                        </div>
                                    )}
                                    {contextPreview ? (
                                        <div className="space-y-2">
                                            {contextPreviewStale && (
                                                <div className="rounded-lg border border-amber-500/25 bg-amber-500/10 p-2 text-xs text-amber-600 dark:text-amber-300">
                                                    项目文件已变化，请复核并重新确认契约后再生成。
                                                </div>
                                            )}
                                            <div className={`rounded-lg border p-3 space-y-3 ${isCurrentContractConfirmed ? 'border-green-500/25 bg-green-500/10' : 'border-border/50 bg-muted/25'}`}>
                                                <div className="flex items-center justify-between text-[11px] text-muted-foreground">
                                                    <span>
                                                        v{contextPreview.context_pack_version} · {WRITING_PROMPT_VERSION} · {contextPreview.budget?.estimated_tokens || 0} tokens / {contextPreview.budget?.estimated_chars || 0} chars
                                                        {contextPreview.budget?.context_window_hint_tokens ? ` · ${(Number(contextPreview.budget.usage_ratio || 0) * 100).toFixed(1)}% of ${contextPreview.budget.context_window_hint_tokens.toLocaleString()}` : ''}
                                                        {contextPreview.budget?.truncation_risk ? ' · 截断风险' : ''}
                                                    </span>
                                                    <span className="font-mono">{contextPreview.budget?.hash?.slice(0, 8)}</span>
                                                </div>
                                                {contextPreview.project_bible?.available === true && (
                                                    <div className="rounded-md border border-primary/15 bg-primary/5 p-2 space-y-1.5">
                                                        <div className="flex items-center justify-between gap-2">
                                                            <div className="text-xs font-semibold text-foreground">全书方向</div>
                                                            <span className="text-[10px] text-primary">已注入</span>
                                                        </div>
                                                        <div className="space-y-1 text-[11px] text-muted-foreground leading-relaxed">
                                                            {previewString(contextPreview.project_bible.genre) && (
                                                                <div>题材：{previewString(contextPreview.project_bible.genre)}</div>
                                                            )}
                                                            {previewString(contextPreview.project_bible.core_conflict) && (
                                                                <div>核心冲突：{truncatePreviewText(previewString(contextPreview.project_bible.core_conflict))}</div>
                                                            )}
                                                            {previewStringList(contextPreview.project_bible.themes).length > 0 && (
                                                                <div>主题：{previewStringList(contextPreview.project_bible.themes).slice(0, 4).join('、')}</div>
                                                            )}
                                                            {previewString(contextPreview.project_bible.protagonist_arc) && (
                                                                <div>主角弧线：{truncatePreviewText(previewString(contextPreview.project_bible.protagonist_arc))}</div>
                                                            )}
                                                            {previewString(contextPreview.project_bible.ending_direction) && (
                                                                <div>结局方向：{truncatePreviewText(previewString(contextPreview.project_bible.ending_direction))}</div>
                                                            )}
                                                            {previewStringList(contextPreview.project_bible.forbidden_moves).length > 0 && (
                                                                <div>全书禁写：{previewStringList(contextPreview.project_bible.forbidden_moves).slice(0, 3).join('；')}</div>
                                                            )}
                                                        </div>
                                                    </div>
                                                )}
                                                <div className="flex items-center justify-between">
                                                    <div className="text-xs font-semibold text-foreground">本章契约</div>
                                                    <span className={`text-[10px] ${isCurrentContractConfirmed ? 'text-green-500' : 'text-amber-500'}`}>
                                                        {isCurrentContractConfirmed ? '已确认' : '待确认'}
                                                    </span>
                                                </div>
                                                <div className="grid grid-cols-[4.5rem_1fr] gap-2 items-center">
                                                    <label className="text-[11px] text-muted-foreground">目标字数</label>
                                                    <input
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.targetWords}
                                                        onChange={e => updateContractDraft({ targetWords: e.target.value })}
                                                        className="bg-background/40 border border-border/40 rounded px-2 py-1 text-xs focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        placeholder="如 3000"
                                                    />
                                                </div>
                                                <div>
                                                    <label className="text-[11px] text-muted-foreground">本章目标</label>
                                                    <textarea
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.sceneFunction}
                                                        onChange={e => updateContractDraft({ sceneFunction: e.target.value })}
                                                        className="mt-1 w-full bg-background/40 border border-border/40 rounded px-2 py-1 text-xs leading-relaxed resize-none focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        rows={3}
                                                        placeholder="本章要完成的叙事功能"
                                                    />
                                                </div>
                                                <div>
                                                    <label className="text-[11px] text-muted-foreground">必须事件（每行一条）</label>
                                                    <textarea
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.requiredBeats}
                                                        onChange={e => updateContractDraft({ requiredBeats: e.target.value })}
                                                        className="mt-1 w-full bg-background/40 border border-border/40 rounded px-2 py-1 text-xs leading-relaxed resize-none focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        rows={3}
                                                        placeholder="模型必须兑现的剧情点"
                                                    />
                                                    <p className="mt-1 text-[11px] text-muted-foreground">需要逐字保留的词语可单独写一行，例如「原词：交班人」。</p>
                                                </div>
                                                <div>
                                                    <label className="text-[11px] text-muted-foreground">禁止事项（每行一条）</label>
                                                    <textarea
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.forbiddenMoves}
                                                        onChange={e => updateContractDraft({ forbiddenMoves: e.target.value })}
                                                        className="mt-1 w-full bg-background/40 border border-border/40 rounded px-2 py-1 text-xs leading-relaxed resize-none focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        rows={2}
                                                        placeholder="不得补设定、不得跳场等"
                                                    />
                                                </div>
                                                <div>
                                                    <label className="text-[11px] text-muted-foreground">章尾钩子</label>
                                                    <textarea
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.endingHook}
                                                        onChange={e => updateContractDraft({ endingHook: e.target.value })}
                                                        className="mt-1 w-full bg-background/40 border border-border/40 rounded px-2 py-1 text-xs leading-relaxed resize-none focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        rows={2}
                                                        placeholder="可留空，由剧情自然收束"
                                                    />
                                                </div>
                                                <div>
                                                    <label className="text-[11px] text-muted-foreground">情绪推进</label>
                                                    <input
                                                        disabled={isGenerating || isLoadingContextPreview}
                                                        value={contractDraft.emotionalTarget}
                                                        onChange={e => updateContractDraft({ emotionalTarget: e.target.value })}
                                                        className="mt-1 w-full bg-background/40 border border-border/40 rounded px-2 py-1 text-xs focus:outline-none focus:ring-1 focus:ring-primary/50"
                                                        placeholder="如 压抑转爆发"
                                                    />
                                                </div>
                                                <button
                                                    disabled={isGenerating || isLoadingContextPreview}
                                                    onClick={handleConfirmContract}
                                                    className="w-full flex items-center justify-center px-3 py-1.5 bg-primary/10 text-primary rounded-md hover:bg-primary/20 transition-colors text-[11px] font-medium"
                                                >
                                                    <Check className="w-3 h-3 mr-1" />
                                                    确认契约
                                                </button>
                                            </div>
                                            <div className="rounded-lg border border-border/50 bg-muted/20 p-3">
                                                <div className="text-xs font-semibold text-foreground mb-1">前文承接</div>
                                                <p className="text-xs text-muted-foreground leading-relaxed line-clamp-4">
                                                    {contextPreview.opening_bridge?.available
                                                        ? (contextPreview.opening_bridge.last_moment || contextPreview.opening_bridge.must_continue_from || contextPreview.opening_bridge.previous_tail_excerpt)
                                                        : contextPreview.opening_bridge?.gap || '没有上一章承接信息'}
                                                </p>
                                                {contextPreview.opening_bridge?.available && (contextPreview.opening_bridge.must_not_repeat || []).length > 0 && (
                                                    <p className="text-[11px] text-amber-600 dark:text-amber-300 mt-2 leading-relaxed">
                                                        避免复述：{(contextPreview.opening_bridge.must_not_repeat || []).slice(0, 2).join(' / ')}
                                                    </p>
                                                )}
                                            </div>
                                            {(contextPreview.context_gaps || []).length > 0 && (
                                                <div className="rounded-lg border border-amber-500/20 bg-amber-500/10 p-3 space-y-1">
                                                    <div className="text-xs font-semibold text-amber-500">缺口提示</div>
                                                    {(contextPreview.context_gaps || []).slice(0, 4).map((gap, idx) => (
                                                        <div key={idx} className="text-[11px] text-amber-700 dark:text-amber-300 leading-relaxed">
                                                            <span className="font-semibold">
                                                                {gap.blocking || gap.must_not_invent || gap.severity === 'blocked' ? '阻塞' : '提醒'}：
                                                            </span>
                                                            {String(gap.message || gap.kind || '未知缺口')}
                                                        </div>
                                                    ))}
                                                </div>
                                            )}
                                            {(contextPreview.knowledge_conflicts || []).length > 0 && (
                                                <div className="rounded-lg border border-red-500/25 bg-red-500/10 p-3 space-y-2">
                                                    <div className="flex items-center text-xs font-semibold text-red-500">
                                                        <ShieldAlert className="w-3 h-3 mr-1" />
                                                        知识库冲突
                                                    </div>
                                                    {(contextPreview.knowledge_conflicts || []).slice(0, 4).map((conflict, idx) => (
                                                        <div key={idx} className="text-[11px] text-red-700 dark:text-red-300 leading-relaxed">
                                                            <div className="font-semibold">{String(conflict.name || '未命名冲突')} · {String(conflict.category || 'unknown')}</div>
                                                            <div>{String(conflict.conflict_reason || conflict.message || '存在冲突事实，生成前建议先确认。')}</div>
                                                        </div>
                                                    ))}
                                                </div>
                                            )}
                                        </div>
                                    ) : (
                                        <p className="text-xs text-muted-foreground">生成前可先刷新上下文，检查本章契约、前文承接、缺口和预算。</p>
                                    )}
                                </div>

                                <div className="space-y-2 pt-4 border-t border-border/50">
                                    <div className="flex items-center justify-between gap-2">
                                        <h4 className="font-bold text-foreground text-xs flex items-center">
                                            <ShieldCheck className="w-3 h-3 mr-1 text-green-500" />
                                            质检报告
                                        </h4>
                                        <div className="flex items-center gap-1">
                                            <button
                                                onClick={handleCopyQualityReport}
                                                disabled={!qualityReport}
                                                className="p-1.5 bg-muted/40 text-muted-foreground rounded-md hover:text-foreground hover:bg-muted transition-colors disabled:opacity-40"
                                                title="复制质检报告 JSON"
                                            >
                                                <Copy className="w-3 h-3" />
                                            </button>
                                            <button
                                                onClick={handleAddQualityReportToDebug}
                                                disabled={!qualityReport}
                                                className="p-1.5 bg-muted/40 text-muted-foreground rounded-md hover:text-foreground hover:bg-muted transition-colors disabled:opacity-40"
                                                title="加入设置页调试日志"
                                            >
                                                <Bug className="w-3 h-3" />
                                            </button>
                                            <button
                                                onClick={handleRepairFromQuality}
                                                disabled={generationBusy || !content.trim()}
                                                className="flex items-center px-2 py-1 bg-amber-500/10 text-amber-600 dark:text-amber-400 rounded-md hover:bg-amber-500/20 transition-colors text-[11px] font-medium disabled:opacity-50"
                                                title="携带当前正文、质检问题和确认上下文，让 AI 修复/补写本章"
                                            >
                                                <ShieldAlert className="w-3 h-3 mr-1" />
                                                按质检修复
                                            </button>
                                            <button
                                                onClick={handleAiQualityReview}
                                                disabled={isGenerating || isCheckingQuality || isAiReviewingQuality || !content.trim()}
                                                className="flex items-center px-2 py-1 bg-indigo-500/10 text-indigo-600 dark:text-indigo-400 rounded-md hover:bg-indigo-500/20 transition-colors text-[11px] font-medium disabled:opacity-50"
                                                title="调用当前模型做语义、连贯性和文风复检"
                                            >
                                                <Brain className={`w-3 h-3 mr-1 ${isAiReviewingQuality ? 'animate-pulse' : ''}`} />
                                                {isAiReviewingQuality ? '复检中' : 'AI复检'}
                                            </button>
                                            <button
                                                onClick={() => runQualityCheck({ content, expectStoryTags: false, notify: true })}
                                                disabled={isGenerating || isCheckingQuality || !content.trim()}
                                                className="flex items-center px-2 py-1 bg-primary/10 text-primary rounded-md hover:bg-primary/20 transition-colors text-[11px] font-medium disabled:opacity-50"
                                            >
                                                <RefreshCw className={`w-3 h-3 mr-1 ${isCheckingQuality ? 'animate-spin' : ''}`} />
                                                重新质检
                                            </button>
                                        </div>
                                    </div>
                                    {qualityError && (
                                        <div className="text-xs text-red-400 bg-red-500/10 border border-red-500/20 rounded-lg p-2">
                                            {qualityError}
                                        </div>
                                    )}
                                    {qualityReport ? (
                                        <div className="space-y-2">
                                            <div className={`rounded-lg border p-3 space-y-2 ${qualityStatusClass}`}>
                                                <div className="flex items-center justify-between">
                                                    <div className="text-xs font-semibold">
                                                        {qualityStatusText}
                                                        {qualityCheckedAt && <span className="ml-2 opacity-70">更新 {qualityCheckedAt}</span>}
                                                    </div>
                                                    {isQualityStale && (
                                                        <span className="text-[10px] opacity-80">内容已修改</span>
                                                    )}
                                                </div>
                                                <div className="grid grid-cols-2 gap-2 text-[11px]">
                                                    <div>
                                                        <div className="opacity-70">有效字数</div>
                                                        <div className="font-semibold">{qualityReport.metrics.non_whitespace_chars}</div>
                                                    </div>
                                                    <div>
                                                        <div className="opacity-70">段落</div>
                                                        <div className="font-semibold">{qualityReport.metrics.paragraph_count}</div>
                                                    </div>
                                                    <div>
                                                        <div className="opacity-70">标签</div>
                                                        <div className="font-semibold">{qualityStoryTagText}</div>
                                                    </div>
                                                    <div>
                                                        <div className="opacity-70">承接</div>
                                                        <div className="font-semibold">{qualityBridgeText}</div>
                                                    </div>
                                                    <div>
                                                        <div className="opacity-70">必写点</div>
                                                        <div className="font-semibold">
                                                            {qualityRequiredBeatsCovered}/{qualityRequiredBeatsTotal}
                                                            {qualityRequiredBeatsMissing > 0 && (
                                                                <span className="ml-1 text-amber-500">缺 {qualityRequiredBeatsMissing}</span>
                                                            )}
                                                        </div>
                                                        {aiRequiredBeatReviewed && (
                                                            <div className="mt-0.5 text-[10px] opacity-80">
                                                                AI复核 {aiRequiredBeatReview?.covered}/{aiRequiredBeatReview?.total}
                                                            </div>
                                                        )}
                                                    </div>
                                                    <div>
                                                        <div className="opacity-70">状态/伏笔/时间线</div>
                                                        <div className="font-semibold">
                                                            {qualityReport.metrics.character_state_conflicts}/{qualityReport.metrics.plot_thread_regressions}/{qualityReport.metrics.timeline_order_anomalies}
                                                        </div>
                                                    </div>
                                                </div>
                                            </div>
                                            {qualityReport.issues.length > 0 ? (
                                                <div className="space-y-2">
                                                    {qualityReport.issues.slice(0, 6).map((issue, idx) => (
                                                        <div
                                                            key={`${issue.code}-${idx}`}
                                                            className={`rounded-lg border p-3 ${issue.severity === 'blocked' ? 'border-red-500/20 bg-red-500/10' : 'border-amber-500/20 bg-amber-500/10'}`}
                                                        >
                                                            <div className={`flex items-center text-xs font-semibold ${issue.severity === 'blocked' ? 'text-red-500' : 'text-amber-500'}`}>
                                                                <AlertTriangle className="w-3 h-3 mr-1" />
                                                                {issue.severity === 'blocked' ? '阻断' : '提醒'} · {issue.code}
                                                            </div>
                                                            <p className="text-xs text-foreground/80 leading-relaxed mt-1">{issue.message}</p>
                                                            {issue.evidence && (
                                                                <p className="text-[11px] text-muted-foreground leading-relaxed mt-1 break-words">
                                                                    {issue.evidence}
                                                                </p>
                                                            )}
                                                        </div>
                                                    ))}
                                                </div>
                                            ) : agentReviewReminder ? (
                                                <p className="text-xs text-amber-600 dark:text-amber-400 bg-amber-500/10 border border-amber-500/20 rounded-lg p-2">
                                                    {agentReviewReminder}
                                                </p>
                                            ) : qualityHasActiveAiIssues ? (
                                                <p className="text-xs text-amber-500 bg-amber-500/10 border border-amber-500/20 rounded-lg p-2">
                                                    本地规则未发现空白、截断、复读或工程提示泄漏，但 AI 复检仍发现语义/连贯性问题，请按 AI 复检修复后再保存进长期记忆。
                                                </p>
                                            ) : (
                                                <p className="text-xs text-green-500 bg-green-500/10 border border-green-500/20 rounded-lg p-2">
                                                    没有发现空白、截断、复读或工程提示泄漏。
                                                </p>
                                            )}
                                            {hasStaleAiQualityReport && (
                                                <p className="text-[11px] rounded-lg border border-border/60 bg-muted/30 p-2 text-muted-foreground">
                                                    AI 复检基于旧正文，已不参与当前质检状态；请重新点击 AI复检，让模型复核当前正文。
                                                </p>
                                            )}
                                            {aiQualityHistoryCount > 0 && (
                                                <p className="text-[11px] rounded-lg border border-indigo-500/20 bg-indigo-500/10 p-2 text-indigo-500">
                                                    已保存本章 AI 复检历史 {aiQualityHistoryCount} 条；按质检修复会额外携带 {repairAiQualityHistoryCount} 条旧问题作为防回归约束。
                                                </p>
                                            )}
                                            {combinedQualityStatus && combinedQualityStatus !== 'pass' && (
                                                <p className={`text-[11px] rounded-lg p-2 border ${combinedQualityStatus === 'blocked' ? 'text-red-500 bg-red-500/10 border-red-500/20' : 'text-amber-500 bg-amber-500/10 border-amber-500/20'}`}>
                                                    质检或 AI 复检仍有问题；不会阻止手动保存，但会阻止自动知识提取，避免污染长期记忆。
                                                </p>
                                            )}
                                            {(aiQualityError || aiQualityReport || isAiReviewingQuality) && (
                                                <div className="space-y-2 pt-2">
                                                    <div className="flex items-center justify-between gap-2">
                                                        <div className="text-xs font-semibold text-foreground flex items-center">
                                                            <Brain className="w-3 h-3 mr-1 text-indigo-400" />
                                                            AI 复检
                                                        </div>
                                                        <div className="flex items-center gap-1">
                                                            <button
                                                                onClick={handleCopyAiQualityReport}
                                                                disabled={!aiQualityReport}
                                                                className="p-1.5 bg-muted/40 text-muted-foreground rounded-md hover:text-foreground hover:bg-muted transition-colors disabled:opacity-40"
                                                                title="复制 AI 复检报告 JSON"
                                                            >
                                                                <Copy className="w-3 h-3" />
                                                            </button>
                                                            <button
                                                                onClick={handleAddAiQualityReportToDebug}
                                                                disabled={!aiQualityReport}
                                                                className="p-1.5 bg-muted/40 text-muted-foreground rounded-md hover:text-foreground hover:bg-muted transition-colors disabled:opacity-40"
                                                                title="加入设置页调试日志"
                                                            >
                                                                <Bug className="w-3 h-3" />
                                                            </button>
                                                        </div>
                                                    </div>
                                                    {isAiReviewingQuality && (
                                                        <div className="text-xs text-indigo-500 bg-indigo-500/10 border border-indigo-500/20 rounded-lg p-2 flex items-center">
                                                            <RefreshCw className="w-3 h-3 mr-1 animate-spin" />
                                                            正在调用当前模型复检语义、连贯性和文风...
                                                        </div>
                                                    )}
                                                    {aiQualityError && (
                                                        <div className="text-xs text-red-400 bg-red-500/10 border border-red-500/20 rounded-lg p-2">
                                                            {aiQualityError}
                                                        </div>
                                                    )}
                                                    {aiQualityReport && (
                                                        <div className={`rounded-lg border p-3 space-y-2 ${aiQualityStatusClass}`}>
                                                            <div className="flex items-center justify-between gap-2">
                                                                <div className="text-xs font-semibold">
                                                                    {aiQualityStatusText}
                                                                    {aiQualityCheckedAt && <span className="ml-2 opacity-70">更新 {aiQualityCheckedAt}</span>}
                                                                    {isAiQualityStale && <span className="ml-2 opacity-80">内容已修改</span>}
                                                                </div>
                                                                <div className="text-xs font-bold">{aiQualityReport.score}/100</div>
                                                            </div>
                                                            {isAiQualityStale && (
                                                                <p className="text-[11px] leading-relaxed opacity-80">
                                                                    正文已在本次 AI 复检后修改，此结果仅供参考；重新 AI复检后才会参与保存前判断。
                                                                </p>
                                                            )}
                                                            <p className="text-xs leading-relaxed text-foreground/80">{aiQualityReport.summary}</p>
                                                            {aiQualityReport.strengths.length > 0 && (
                                                                <div className="space-y-1">
                                                                    <div className="text-[11px] font-semibold opacity-80">优点</div>
                                                                    {aiQualityReport.strengths.slice(0, 3).map((item, idx) => (
                                                                        <p key={idx} className="text-[11px] leading-relaxed opacity-80">{item}</p>
                                                                    ))}
                                                                </div>
                                                            )}
                                                            {aiQualityReport.issues.length > 0 && (
                                                                <div className="space-y-2">
                                                                    {aiQualityReport.issues.slice(0, 5).map((issue, idx) => (
                                                                        <div
                                                                            key={`${issue.code}-${idx}`}
                                                                            className={`rounded-md border p-2 ${issue.severity === 'blocked' ? 'border-red-500/20 bg-red-500/10' : 'border-amber-500/20 bg-amber-500/10'}`}
                                                                        >
                                                                            <div className={`text-[11px] font-semibold ${issue.severity === 'blocked' ? 'text-red-500' : 'text-amber-500'}`}>
                                                                                {issue.severity === 'blocked' ? '阻断' : '提醒'} · {issue.code}
                                                                            </div>
                                                                            <p className="text-[11px] leading-relaxed text-foreground/80 mt-1">{issue.message}</p>
                                                                            {issue.evidence && (
                                                                                <p className="text-[10px] leading-relaxed text-muted-foreground mt-1 break-words">{issue.evidence}</p>
                                                                            )}
                                                                        </div>
                                                                    ))}
                                                                </div>
                                                            )}
                                                            {aiQualityReport.suggested_actions.length > 0 && (
                                                                <div className="space-y-1">
                                                                    <div className="text-[11px] font-semibold opacity-80">建议</div>
                                                                    {aiQualityReport.suggested_actions.slice(0, 4).map((item, idx) => (
                                                                        <p key={idx} className="text-[11px] leading-relaxed opacity-80">{item}</p>
                                                                    ))}
                                                                </div>
                                                            )}
                                                        </div>
                                                    )}
                                                </div>
                                            )}
                                        </div>
                                    ) : (
                                        <p className="text-xs text-muted-foreground">
                                            生成完成后会自动质检；也可以在编辑正文后手动重新质检。
                                        </p>
                                    )}
                                </div>

                                </div>

                                <div className={`space-y-6 ${showMemoryPanel ? '' : 'hidden'}`}>
                                <div className="space-y-2 pt-4 border-t border-border/50">
                                    <div className="flex items-center justify-between gap-2">
                                        <h4 className="font-bold text-foreground text-xs flex items-center">
                                            <Brain className="w-3 h-3 mr-1 text-indigo-400" />
                                            状态变化候选
                                        </h4>
                                        <button
                                            onClick={handlePreviewStateDelta}
                                            disabled={isGenerating || isPreviewingStateDelta || isQualityStale || !content.trim() || combinedQualityStatus !== 'pass'}
                                            className="flex items-center px-2 py-1 bg-indigo-500/10 text-indigo-400 rounded-md hover:bg-indigo-500/20 transition-colors text-[11px] font-medium disabled:opacity-50"
                                        >
                                            <RefreshCw className={`w-3 h-3 mr-1 ${isPreviewingStateDelta ? 'animate-spin' : ''}`} />
                                            预览
                                        </button>
                                    </div>
                                    <p className="text-[11px] text-muted-foreground leading-relaxed">
                                        请核对原文证据和知情角色，保存正文后勾选确认。重写后首次确认会替换本章旧记录，同一版本可分批补录。
                                    </p>
                                    {stateDeltaSyncStatus && (
                                        <div className={`rounded-lg border p-3 text-[11px] leading-relaxed ${stateDeltaSyncStatus.status === 'stale'
                                            ? 'border-amber-500/20 bg-amber-500/10 text-amber-700 dark:text-amber-300'
                                            : stateDeltaSyncStatus.status === 'synced'
                                                ? 'border-green-500/20 bg-green-500/10 text-green-700 dark:text-green-300'
                                                : 'border-border/50 bg-muted/20 text-muted-foreground'
                                            }`}>
                                            <div className="flex items-center justify-between gap-2">
                                                <span>{stateDeltaSyncStatus.message}</span>
                                                <button
                                                    onClick={() => void refreshStateDeltaSync()}
                                                    disabled={isGenerating || isCheckingStateDeltaSync}
                                                    className="shrink-0 flex items-center px-2 py-1 bg-background/60 rounded-md hover:bg-background transition-colors disabled:opacity-50"
                                                >
                                                    <RefreshCw className={`w-3 h-3 mr-1 ${isCheckingStateDeltaSync ? 'animate-spin' : ''}`} />
                                                    检查
                                                </button>
                                            </div>
                                            {stateDeltaSyncStatus.status === 'stale' && (
                                                <div className="mt-2 flex items-center gap-2">
                                                    <button
                                                        onClick={handlePreviewStateDelta}
                                                        disabled={isGenerating || isPreviewingStateDelta || isQualityStale || !content.trim() || combinedQualityStatus !== 'pass'}
                                                        className="flex-1 flex items-center justify-center px-2 py-1.5 bg-indigo-500/10 text-indigo-500 rounded-md hover:bg-indigo-500/20 transition-colors disabled:opacity-50"
                                                    >
                                                        <RefreshCw className="w-3 h-3 mr-1" />
                                                        重新抽取同步
                                                    </button>
                                                    <button
                                                        onClick={handleRollbackStateDelta}
                                                        disabled={isGenerating || isRollingBackStateDelta}
                                                        className="flex-1 flex items-center justify-center px-2 py-1.5 bg-amber-500/10 text-amber-600 dark:text-amber-300 rounded-md hover:bg-amber-500/20 transition-colors disabled:opacity-50"
                                                    >
                                                        <RotateCcw className={`w-3 h-3 mr-1 ${isRollingBackStateDelta ? 'animate-spin' : ''}`} />
                                                        回滚本章状态
                                                    </button>
                                                </div>
                                            )}
                                        </div>
                                    )}
                                    {stateDeltaError && (
                                        <div className="text-xs text-red-400 bg-red-500/10 border border-red-500/20 rounded-lg p-2">
                                            {stateDeltaError}
                                        </div>
                                    )}
                                    {stateDeltaReport && (
                                        <div className="space-y-2">
                                            <div className="rounded-lg border border-indigo-500/20 bg-indigo-500/10 p-3 text-xs text-indigo-300">
                                                <div className="font-medium">{stateDeltaReport.chapter_ref}</div>
                                                <div className="mt-1 text-[11px] text-indigo-300/80">
                                                    {stateDeltaReport.candidates.length} 条候选 · 已选 {selectedStateDeltaIndices.length} · 可用 {stateDeltaReport.valid_count} · 提醒 {stateDeltaReport.warning_count} · 阻断 {stateDeltaReport.blocked_count}
                                                </div>
                                            </div>
                                            <div className="flex items-center gap-2">
                                                <button
                                                    onClick={handleApplyStateDelta}
                                                    disabled={isGenerating || isApplyingStateDelta || isQualityStale || combinedQualityStatus !== 'pass' || selectedStateDeltaIndices.length === 0}
                                                    className="flex-1 flex items-center justify-center px-2 py-2 bg-indigo-500 text-white rounded-md hover:bg-indigo-600 transition-colors text-[11px] font-semibold disabled:opacity-50"
                                                >
                                                    {isApplyingStateDelta ? <RefreshCw className="w-3 h-3 mr-1 animate-spin" /> : <Check className="w-3 h-3 mr-1" />}
                                                    确认写入长期记忆
                                                </button>
                                                <button
                                                    onClick={() => setSelectedStateDeltaIndices(stateDeltaReport.candidates
                                                        .map((candidate, index) => candidate.validation_status === 'blocked' ? -1 : index)
                                                        .filter(index => index >= 0))}
                                                    className="px-2 py-2 bg-muted text-muted-foreground rounded-md hover:bg-muted/80 transition-colors text-[11px] font-medium"
                                                >
                                                    全选可用
                                                </button>
                                            </div>
                                            {stateDeltaApplyReport && (
                                                <div className="rounded-lg border border-green-500/20 bg-green-500/10 p-3 text-[11px] text-green-700 dark:text-green-300 leading-relaxed">
                                                    已写入 {stateDeltaApplyReport.applied_count} 条，新增 {stateDeltaApplyReport.created_count}，更新 {stateDeltaApplyReport.updated_count}，人物状态 {stateDeltaApplyReport.character_state_count || 0}，简报 {stateDeltaApplyReport.summary_count || 0}，跳过 {stateDeltaApplyReport.skipped_count}。
                                                    {stateDeltaApplyReport.character_state_error && (
                                                        <span className="block mt-1 text-amber-600 dark:text-amber-300">
                                                            {stateDeltaApplyReport.character_state_error}
                                                        </span>
                                                    )}
                                                    {stateDeltaApplyReport.summary_error && (
                                                        <span className="block mt-1 text-amber-600 dark:text-amber-300">
                                                            {stateDeltaApplyReport.summary_error}
                                                        </span>
                                                    )}
                                                </div>
                                            )}
                                            {stateDeltaRollbackReport && (
                                                <div className="rounded-lg border border-amber-500/20 bg-amber-500/10 p-3 text-[11px] text-amber-700 dark:text-amber-300 leading-relaxed">
                                                    已回滚本章状态：删除知识 {stateDeltaRollbackReport.removed_knowledge_entries}，更新知识 {stateDeltaRollbackReport.updated_knowledge_entries}，人物状态 {stateDeltaRollbackReport.removed_character_states}，简报 {stateDeltaRollbackReport.removed_summaries}，同步记录 {stateDeltaRollbackReport.removed_sync_records}。
                                                </div>
                                            )}
                                            {stateDeltaReport.warnings.length > 0 && (
                                                <div className="rounded-lg border border-amber-500/20 bg-amber-500/10 p-3 space-y-1">
                                                    {stateDeltaReport.warnings.slice(0, 3).map((warning, idx) => (
                                                        <div key={idx} className="text-[11px] text-amber-700 dark:text-amber-300 leading-relaxed">
                                                            {warning}
                                                        </div>
                                                    ))}
                                                </div>
                                            )}
                                            <div className="space-y-2">
                                                {stateDeltaReport.candidates.map((candidate, idx) => (
                                                    <div
                                                        key={`${candidate.category}-${candidate.name}-${idx}`}
                                                        className={`rounded-lg border p-3 ${candidate.validation_status === 'blocked'
                                                            ? 'border-red-500/20 bg-red-500/10'
                                                            : candidate.validation_status === 'warning'
                                                                ? 'border-amber-500/20 bg-amber-500/10'
                                                                : 'border-border/50 bg-muted/20'
                                                            }`}
                                                    >
                                                        <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
                                                            <label className="flex items-center gap-2 min-w-0">
                                                                <input
                                                                    type="checkbox"
                                                                    checked={selectedStateDeltaIndices.includes(idx)}
                                                                    disabled={candidate.validation_status === 'blocked'}
                                                                    onChange={() => toggleStateDeltaSelection(idx)}
                                                                    className="w-3 h-3 accent-indigo-500 shrink-0"
                                                                />
                                                                <span className="truncate">{candidate.category} · {candidate.change_type} · {candidate.validation_status}</span>
                                                            </label>
                                                            <span className="shrink-0">{Math.round(candidate.confidence * 100)}%</span>
                                                        </div>
                                                        <div className="text-xs font-semibold text-foreground mt-1">{candidate.name}</div>
                                                        <p className="text-xs text-muted-foreground leading-relaxed mt-1">{candidate.summary}</p>
                                                        <p className="mt-1 text-[11px] leading-relaxed text-foreground/80 break-words">
                                                            {candidate.known_by?.length
                                                                ? '明确知情角色为' + candidate.known_by.join('、')
                                                                : '未标明知情角色，不推断在场人物知情。'}
                                                        </p>
                                                        {candidate.evidence && (
                                                            <p className="text-[11px] text-foreground/70 leading-relaxed mt-2 border-l-2 border-indigo-500/30 pl-2">
                                                                {candidate.evidence}
                                                            </p>
                                                        )}
                                                        {candidate.validation_issues.length > 0 && (
                                                            <div className="mt-2 space-y-1">
                                                                {candidate.validation_issues.slice(0, 3).map((issue, issueIdx) => (
                                                                    <div key={`${issue.code}-${issueIdx}`} className={`text-[11px] leading-relaxed ${issue.severity === 'blocked' ? 'text-red-500' : 'text-amber-500'}`}>
                                                                        {issue.code}: {issue.message}
                                                                    </div>
                                                                ))}
                                                            </div>
                                                        )}
                                                    </div>
                                                ))}
                                            </div>
                                        </div>
                                    )}
                                </div>

                                </div>

                                <div className={`space-y-6 ${showDraftPanel ? '' : 'hidden'}`}>
                                {/* 写作技能选择器 */}
                                <div className="space-y-3">
                                    <div className="flex items-center justify-between gap-3">
                                        <h4 className="font-bold text-foreground flex items-center">
                                            <Brain className="w-3.5 h-3.5 mr-1.5 text-purple-400" />
                                            写作技能
                                        </h4>
                                        <button
                                            type="button"
                                            onClick={() => setWritingSkillInjectionEnabled(!writingSkillInjectionEnabled)}
                                            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${writingSkillInjectionEnabled ? 'bg-primary' : 'bg-muted-foreground/30'}`}
                                            title={writingSkillInjectionEnabled ? '关闭写作 skill 注入' : '启用写作 skill 注入'}
                                        >
                                            <span className={`inline-block h-4 w-4 rounded-full bg-white shadow transition ${writingSkillInjectionEnabled ? 'translate-x-6' : 'translate-x-1'}`} />
                                        </button>
                                    </div>
                                    <div className="grid grid-cols-1 gap-2">
                                        <label className="flex items-center justify-between rounded-lg border border-border/50 bg-muted/20 px-3 py-2">
                                            <span className="text-xs text-foreground">本书独立风格 skill</span>
                                            <input
                                                type="checkbox"
                                                checked={projectStyleSkillEnabled}
                                                onChange={e => void toggleProjectStyleSkill(e.target.checked)}
                                                className="accent-primary"
                                            />
                                        </label>
                                        <label className="flex items-center justify-between rounded-lg border border-border/50 bg-muted/20 px-3 py-2">
                                            <span className="text-xs text-foreground">保存后沉淀本章风格</span>
                                            <input
                                                type="checkbox"
                                                checked={projectStyleSkillAutoUpdate}
                                                onChange={e => setProjectStyleSkillAutoUpdate(e.target.checked)}
                                                disabled={!projectStyleSkillEnabled}
                                                className="accent-primary disabled:opacity-40"
                                            />
                                        </label>
                                    </div>
                                    <p className="text-[11px] text-muted-foreground leading-relaxed">
                                        {writingSkillInjectionEnabled
                                            ? '生成时会按 P1/P2/P3 优先级注入 skill；冲突时优先级更高的 skill 生效。'
                                            : '当前已关闭 skill 注入，生成不会读取或查询写作技能。'}
                                    </p>
                                    {activeSkillIds.length > 0 && (
                                        <div className="space-y-1">
                                            {activeSkills.map((skill, idx) => (
                                                <div key={skill.id} className={`flex min-h-[3.25rem] items-center justify-between gap-2 overflow-hidden px-3 py-1.5 border rounded-lg ${idx === 0 ? 'bg-purple-500/15 border-purple-500/30' : 'bg-purple-500/10 border-purple-500/20'}`}>
                                                    <div className="min-w-0">
                                                        <div className="flex items-center gap-1">
                                                            <span className="text-[10px] font-bold text-purple-300">P{idx + 1}</span>
                                                            <span className="text-xs font-medium text-purple-300 truncate">{skill.name}</span>
                                                        </div>
                                                        <div className="text-[10px] leading-4 text-muted-foreground line-clamp-1">{skill.description}</div>
                                                    </div>
                                                    <div className="flex items-center gap-1 shrink-0">
                                                        <button
                                                            onClick={() => moveActiveSkill(skill.id, -1)}
                                                            disabled={idx === 0}
                                                            className="p-1 text-muted-foreground hover:text-foreground disabled:opacity-30"
                                                            title="提高优先级"
                                                        >
                                                            <ArrowUp className="w-3 h-3" />
                                                        </button>
                                                        <button
                                                            onClick={() => moveActiveSkill(skill.id, 1)}
                                                            disabled={idx === activeSkills.length - 1}
                                                            className="p-1 text-muted-foreground hover:text-foreground disabled:opacity-30"
                                                            title="降低优先级"
                                                        >
                                                            <ArrowDown className="w-3 h-3" />
                                                        </button>
                                                        <button
                                                            onClick={() => setActiveSkillIds(activeSkillIds.filter(id => id !== skill.id))}
                                                            className="p-1 text-muted-foreground hover:text-red-400 transition-colors"
                                                            title="移除技能"
                                                        >
                                                            <X className="w-3 h-3" />
                                                        </button>
                                                    </div>
                                                </div>
                                            ))}
                                        </div>
                                    )}
                                    {availableSkills.length > 0 ? (
                                        <div className="relative">
                                            <button
                                                onClick={() => setShowSkillPicker(!showSkillPicker)}
                                                className="text-xs text-primary hover:text-primary/80 transition-colors"
                                            >
                                                + 选择技能...
                                            </button>
                                            {showSkillPicker && (
                                                <div className="absolute left-0 top-6 z-10 w-72 bg-background border border-border/50 rounded-lg shadow-xl p-2 space-y-1">
                                                    {availableSkills.filter(s => !activeSkillIds.includes(s.id)).map(skill => (
                                                        <button
                                                            key={skill.id}
                                                            onClick={() => {
                                                                if (!activeSkillIds.includes(skill.id)) {
                                                                    setActiveSkillIds([...activeSkillIds, skill.id]);
                                                                }
                                                                setShowSkillPicker(false);
                                                            }}
                                                            className="w-full text-left px-3 py-2 text-xs hover:bg-muted/50 rounded transition-colors"
                                                        >
                                                            <div className="font-medium">{skill.name}</div>
                                                            <div className="text-muted-foreground line-clamp-2">{skill.description}</div>
                                                        </button>
                                                    ))}
                                                    {availableSkills.filter(s => !activeSkillIds.includes(s.id)).length === 0 && (
                                                        <p className="text-xs text-muted-foreground px-3 py-2">所有技能已选中</p>
                                                    )}
                                                </div>
                                            )}
                                        </div>
                                    ) : (
                                        <p className="text-xs text-muted-foreground">暂无可用技能，请先在"写作技能"页面创建并分析</p>
                                    )}
                                </div>

                                {/* 弧摘要生成区域 */}
                                <div className="space-y-2 pt-4 border-t border-border/50">
                                    <h4 className="font-bold text-foreground flex items-center text-xs">
                                        <FileText className="w-3 h-3 mr-1 text-amber-500" />
                                        阶段性弧摘要
                                    </h4>
                                    <p className="text-[11px] text-muted-foreground opacity-70">
                                        将当前章前 5 章内容提炼为摘要，供后续 Agent 写作时高效查阅
                                    </p>
                                    <button
                                        onClick={handleGenerateArcSummary}
                                        disabled={isGeneratingSummary || isGenerating}
                                        className="w-full flex items-center justify-center py-2 px-3 bg-amber-500/10 text-amber-600 dark:text-amber-400 rounded-lg hover:bg-amber-500/20 transition-all text-xs font-medium disabled:opacity-50"
                                    >
                                        {isGeneratingSummary ? <RefreshCw className="w-3 h-3 mr-1.5 animate-spin" /> : <FileText className="w-3 h-3 mr-1.5" />}
                                        {isGeneratingSummary ? '正在提炼摘要...' : '生成当前弧摘要'}
                                    </button>
                                </div>
                                {agentActions.length > 0 && (
                                    <div className="space-y-2 pt-4 border-t border-border/50">
                                        <h4 className="font-bold text-foreground flex items-center text-xs">
                                            <Sparkles className="w-3 h-3 mr-1 text-primary" />
                                            Agent 写作记录
                                        </h4>
                                        <div className="bg-muted border border-border/60 rounded-lg p-3 max-h-40 overflow-y-auto custom-scrollbar space-y-2">
                                            {agentActions.map((act, idx) => (
                                                <div key={idx} className="text-xs text-muted-foreground font-mono flex items-start">
                                                    <span className="text-teal-500 mr-1.5 opacity-80">{`>`}</span>
                                                    <span className="min-w-0 break-all">{act}</span>
                                                </div>
                                            ))}
                                            {isGenerating && (
                                                <div className="text-xs text-primary font-mono animate-pulse flex items-center">
                                                    <span className="mr-1.5">{`-`}</span>
                                                    生成中…
                                                </div>
                                            )}
                                        </div>
                                    </div>
                                )}
                                </div>
                            </div>

                            {/* 生成按钮区 */}
                            <div className={cn(
                                "p-4 border-t border-border/50 bg-background/50 backdrop-blur-sm",
                                isMobile && "pb-[calc(1rem+env(safe-area-inset-bottom))]"
                            )}>
                                <button
                                    className="w-full flex items-center justify-center py-3 bg-primary text-primary-foreground rounded-xl shadow-md shadow-primary/20 hover:bg-primary/90 transition-all font-bold text-sm disabled:opacity-50"
                                    onClick={handleGenerate}
                                    disabled={generationBusy}
                                >
                                    {isGenerating ? <RefreshCw className="w-4 h-4 mr-2 animate-spin" /> : <Sparkles className="w-4 h-4 mr-2" />}
                                    {isGenerating
                                        ? generationMode === 'quality-repair' ? 'AI 正在修复本章...' : 'AI 正在撰写本章...'
                                        : 'AI 一键生成本章'}
                                </button>
                                <p className="text-center text-[10px] text-muted-foreground mt-2 opacity-60">
                                    收到完整正文后替换编辑稿，停止或失败将保留原稿。
                                </p>
                            </div>
                        </div>
                    </motion.div>
                )}
            </AnimatePresence>
        </div>
    );
}
