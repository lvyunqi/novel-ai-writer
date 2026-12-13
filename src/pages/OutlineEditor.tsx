import React, { useState, useEffect, useCallback } from 'react';
import { motion } from 'framer-motion';
import { Save, FileEdit, GripVertical, Settings2, Plus, CornerDownRight, FileText, Loader2, Package, Sparkles, X } from 'lucide-react';
import { cn } from '../lib/utils';
import { chapterFilename, volumeFolder } from '../lib/chapterPaths';
import { cancelAgentWrite, type GenericResult, type ChapterEntry } from '../lib/api';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { useAppStore } from '../store';
import { useShallow } from 'zustand/react/shallow';
import { showToast } from '../components/ui/ToastContainer';
import { appConfirm } from '../components/ui/AppDialog';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';
import { useCompactLayout } from '../lib/platform';
import {
    correlatedStreamPayload,
    outlineBatchSize,
    runOutlineBatches,
    type ChapterSummaryUpdate,
    type OutlineBatchKind,
    type OutlineBatchResult,
    type OutlineGenerationTarget,
    parseChapterSummaryUpdates,
    parseChapterTitleUpdates,
} from '../lib/outlineProtocol';

// 对应 Rust 的 OutlineNodeData
interface OutlineNode {
    id: string;
    level: number;
    title: string;
    summary: string;
    status: string;
    key_events: string[];
    characters_involved: string[];
    custom_requirements?: string;
    children?: OutlineNode[];
    isExpanded?: boolean; // 前端 UI 状态
}

interface OutlineData {
    title: string;
    total_target_chapters: number;
    volumes: OutlineNode[];
}

interface ProjectThemeData {
    title?: string;
    genre?: string;
    core_conflict?: string;
    plot_outline?: string;
    themes?: string[];
    ending_direction?: string;
    protagonist_arc?: string;
    forbidden_moves?: string[];
    volumes?: Array<Record<string, any>>;
}

interface KnowledgeEntry {
    category?: string;
    name?: string;
    description?: string;
    status?: string;
    attributes?: Record<string, any>;
}

function createStreamRequestId(prefix: string): string {
    const uuid = typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
        ? crypto.randomUUID()
        : `${Date.now()}-${Math.random().toString(36).slice(2)}`;
    return `${prefix}-${uuid}`;
}

interface OutlineTask extends OutlineBatchResult {
    kind: OutlineBatchKind;
    volumeId: string;
    running: boolean;
}

// Persist only a paused target list. No prompt, text, credentials or model
// output. Resuming is always explicit and rechecks stable IDs and positions.
function rememberBatch(project: string, task: OutlineTask | null) {
    const key = 'outline:paused:' + project;
    try {
        if (!task) localStorage.removeItem(key);
        else {
            const { kind, volumeId, current, total, failed, pending } = task;
            localStorage.setItem(key, JSON.stringify({ kind, volumeId, current, total, failed, pending }));
        }
    } catch {
        showToast('无法在本机保存大纲任务进度，请在本页完成重试。', 'warning');
    }
}

function pausedBatch(project: string): OutlineTask | null {
    try {
        const task = JSON.parse(localStorage.getItem('outline:paused:' + project) || 'null') as OutlineTask | null;
        if (!task || !['title', 'summary'].includes(task.kind) || typeof task.volumeId !== 'string'
            || !Number.isSafeInteger(task.current) || task.current < 0 || !Number.isSafeInteger(task.total)
            || !Array.isArray(task.pending) || !Array.isArray(task.failed)
            || task.current + task.pending.length + task.failed.length !== task.total
            || task.current >= task.total || [...task.pending, ...task.failed].some(target =>
                typeof target?.chapterId !== 'string' || !Number.isSafeInteger(target.chapterIndex))) return null;
        return { ...task, running: false };
    } catch {
        return null;
    }
}

function countVolumeChapters(volume?: OutlineNode): number {
    return volume?.children?.filter(child => child.level === 2).length || 0;
}

function getVolumeChapterOffset(outline: OutlineNode[], volumeId?: string): number {
    let offset = 0;
    for (const volume of outline) {
        if (volume.id === volumeId) return offset;
        offset += countVolumeChapters(volume);
    }
    return offset;
}

function chapterNumbers(outline: OutlineNode[]): Map<string, number> {
    const numbers = new Map<string, number>();
    for (const volume of outline) {
        for (const node of volume.children || []) {
            if (node.level === 2) numbers.set(node.id, numbers.size + 1);
        }
    }
    return numbers;
}

const KNOWLEDGE_CATEGORY_LABELS: Record<string, string> = {
    character: '角色',
    relationship: '关系',
    faction: '势力',
    system_rule: '体系规则',
    location: '地点',
    item: '物品',
    event: '历史事件',
    world: '世界观',
};

function compactText(value: any, maxLength = 500): string {
    const text = typeof value === 'string'
        ? value
        : value === undefined || value === null
            ? ''
            : JSON.stringify(value);
    const cleaned = text.replace(/\r/g, '').replace(/\n{3,}/g, '\n\n').trim();
    if (cleaned.length <= maxLength) return cleaned;
    return `${cleaned.slice(0, maxLength).trim()}...`;
}

function textValue(value: any, fallback = ''): string {
    if (typeof value === 'string') return value.trim();
    if (typeof value === 'number' || typeof value === 'boolean') return String(value);
    return fallback;
}

function textArray(value: any): string[] {
    if (Array.isArray(value)) {
        return value
            .map(item => typeof item === 'string' ? item : textValue(item?.name || item?.title || item?.description))
            .map(item => item.trim())
            .filter(Boolean);
    }
    if (typeof value === 'string') {
        return value.split(/[，,、\n]/).map(item => item.trim()).filter(Boolean);
    }
    return [];
}

function formatArray(values?: any[], empty = '（暂无）'): string {
    const items = textArray(values);
    return items.length > 0 ? items.join('；') : empty;
}

function findParentNode(nodes: OutlineNode[], id?: string, parent?: OutlineNode): OutlineNode | null {
    if (!id) return null;
    for (const node of nodes) {
        if (node.id === id) return parent || null;
        const found = findParentNode(node.children || [], id, node);
        if (found) return found;
    }
    return null;
}

function formatVolumeRoadmap(volumes: OutlineNode[]): string {
    if (volumes.length === 0) return '（暂无分卷路线）';
    return volumes.map((volume, index) => {
        const chapterCount = volume.children?.length || 0;
        const custom = volume.custom_requirements ? `\n  约束：${compactText(volume.custom_requirements, 220)}` : '';
        return `${index + 1}. ${volume.title}（${chapterCount}章）: ${compactText(volume.summary || '待补充', 260)}${custom}`;
    }).join('\n');
}

function formatVolumeContinuityContext(volumes: OutlineNode[], selectedVolumeId?: string): string {
    const volumeIndex = volumes.findIndex(volume => volume.id === selectedVolumeId);
    if (volumeIndex < 0) return '（未定位到当前卷）';

    const previousVolumes = volumes.slice(0, volumeIndex);
    const currentVolume = volumes[volumeIndex];
    const futureVolumes = volumes.slice(volumeIndex + 1);
    const previousText = previousVolumes.length > 0
        ? previousVolumes.map((volume, index) => {
            const chapters = volume.children?.filter(child => child.level === 2) || [];
            const closingChapters = chapters
                .filter(chapter => chapter.summary?.trim() || chapter.custom_requirements?.trim())
                .slice(-3)
                .map((chapter, chapterIndex) => `    尾声锚点${chapterIndex + 1}：${chapter.title} - ${compactText(chapter.summary || chapter.custom_requirements, 180)}`)
                .join('\n');
            return [
                `第${index + 1}卷《${volume.title}》`,
                `  已确认卷纲：${compactText(volume.summary || '待补充', 360)}`,
                volume.custom_requirements ? `  约束/交接：${compactText(volume.custom_requirements, 260)}` : '',
                closingChapters,
            ].filter(Boolean).join('\n');
        }).join('\n')
        : '（当前为第一卷，无前序卷；必须承担开篇建制和第一驱动力）';

    const futureText = futureVolumes.length > 0
        ? futureVolumes.slice(0, 4).map((volume, index) => [
            `第${volumeIndex + index + 2}卷《${volume.title}》`,
            `  远期职责：${compactText(volume.summary || '待补充', 260)}`,
            volume.custom_requirements ? `  不能提前透支：${compactText(volume.custom_requirements, 180)}` : '',
        ].filter(Boolean).join('\n')).join('\n')
        : '（当前为最后一卷；必须收束主线、兑现伏笔、完成结局方向）';

    return [
        '【前序卷已确认结论】',
        previousText,
        '',
        '【当前卷必须完成的承接】',
        `第${volumeIndex + 1}卷《${currentVolume.title}》：${compactText(currentVolume.summary || '待补充', 420)}`,
        currentVolume.custom_requirements ? `当前卷硬约束：${compactText(currentVolume.custom_requirements, 300)}` : '当前卷硬约束：未设定',
        '',
        '【后续卷远期锚点】',
        futureText,
    ].join('\n');
}

function formatChapterAnchors(chapters: OutlineNode[], startIndex?: number, endIndex?: number, chapterOffset = 0, targetIds?: Set<string>): string {
    if (chapters.length === 0) return '（暂无章节锚点）';
    const hasRange = startIndex !== undefined && endIndex !== undefined;
    const startLocalIndex = hasRange ? Math.max(1, (startIndex || 1) - chapterOffset) : 1;
    const endLocalIndex = hasRange ? Math.max(1, (endIndex || chapterOffset + chapters.length) - chapterOffset) : chapters.length;
    const minIndex = hasRange ? Math.max(1, startLocalIndex - 4) : 1;
    const maxIndex = hasRange ? Math.min(chapters.length, endLocalIndex + 4) : Math.min(chapters.length, 12);
    return chapters
        .map((chapter, idx) => ({ chapter, localIndex: idx + 1, globalIndex: chapterOffset + idx + 1 }))
        .filter(({ localIndex, chapter }) => {
            if (localIndex >= minIndex && localIndex <= maxIndex) return true;
            if (!hasRange) return localIndex > chapters.length - 4;
            return Boolean(chapter.summary?.trim()) && (localIndex <= 3 || localIndex > chapters.length - 3);
        })
        .map(({ chapter, globalIndex }) => {
            const marker = targetIds?.has(chapter.id)
                ? '目标'
                : chapter.summary?.trim()
                    ? '锚点'
                    : '待补齐';
            const body = chapter.summary?.trim() || chapter.custom_requirements || '待补齐';
            return `第${globalIndex}章【${marker}】${chapter.title}: ${compactText(body, 180)}`;
        })
        .join('\n');
}

function formatKnowledgeContext(entries: KnowledgeEntry[]): string {
    if (entries.length === 0) return '（暂无知识库条目）';
    return Object.entries(KNOWLEDGE_CATEGORY_LABELS)
        .map(([category, label]) => {
            const rows = entries
                .filter(entry => entry.category === category && entry.name)
                .slice(0, 8)
                .map(entry => {
                    const desc = entry.description || compactText(entry.attributes, 120);
                    const status = entry.status ? `/${entry.status}` : '';
                    return `- ${entry.name}${status}: ${compactText(desc, 160)}`;
                });
            return rows.length > 0 ? `【${label}】\n${rows.join('\n')}` : '';
        })
        .filter(Boolean)
        .join('\n');
}

function buildOutlineContextPack(args: {
    theme: ProjectThemeData | null;
    outlineTitle: string;
    outlineTargetChapters: number;
    outline: OutlineNode[];
    selectedNode: OutlineNode;
    draftSummary?: string;
    draftCustomRequirements?: string;
    knowledgeEntries?: KnowledgeEntry[];
    targetRange?: { start: number; end: number; ids: Set<string> };
}): string {
    const parentVolume = args.selectedNode.level === 1
        ? args.selectedNode
        : findParentNode(args.outline, args.selectedNode.id);
    const volume = parentVolume || args.selectedNode;
    const volumeIndex = Math.max(0, args.outline.findIndex(item => item.id === volume.id));
    const themeVolume = args.theme?.volumes?.[volumeIndex] || {};
    const previousVolume = volumeIndex > 0 ? args.outline[volumeIndex - 1] : null;
    const nextVolume = volumeIndex >= 0 && volumeIndex < args.outline.length - 1 ? args.outline[volumeIndex + 1] : null;
    const chapters = volume.children || [];
    const chapterOffset = getVolumeChapterOffset(args.outline, volume.id);
    const localChapterIndex = args.selectedNode.level === 2
        ? chapters.findIndex(chapter => chapter.id === args.selectedNode.id) + 1
        : 0;
    const chapterIndex = localChapterIndex > 0 ? chapterOffset + localChapterIndex : 0;
    const previousChapter = localChapterIndex > 1 ? chapters[localChapterIndex - 2] : null;
    const nextChapter = localChapterIndex > 0 && localChapterIndex < chapters.length ? chapters[localChapterIndex] : null;

    return [
        '【项目圣经】',
        `书名：${args.theme?.title || args.outlineTitle || '未命名小说'}`,
        `类型：${args.theme?.genre || '未设定'}`,
        `目标篇幅：${args.outlineTargetChapters || chapters.length || '未设定'}章`,
        `核心冲突：${compactText(args.theme?.core_conflict || '未设定', 420)}`,
        `全书主线：${compactText(args.theme?.plot_outline || '未设定', 700)}`,
        `主题：${formatArray(args.theme?.themes)}`,
        `主角弧线：${compactText(args.theme?.protagonist_arc || '未设定', 360)}`,
        `结局方向：${compactText(args.theme?.ending_direction || '未设定', 360)}`,
        `全书禁写：${formatArray(args.theme?.forbidden_moves)}`,
        '',
        '【分卷路线图】',
        formatVolumeRoadmap(args.outline),
        '',
        '【分卷连续性上下文】',
        formatVolumeContinuityContext(args.outline, volume.id),
        '',
        '【当前卷定位】',
        `当前卷：第${volumeIndex + 1}卷 ${volume.title}`,
        `卷概要：${compactText(args.draftSummary || volume.summary || '待补充', 520)}`,
        `卷职责/约束：${compactText(args.draftCustomRequirements || volume.custom_requirements || themeVolume.role || '未设定', 520)}`,
        `初始化卷尾交接：${compactText(themeVolume.ending_handoff || '未设定', 260)}`,
        `上一卷直接承接：${previousVolume ? `${previousVolume.title} - ${compactText(previousVolume.summary, 360)}` : '无'}`,
        `下一卷交接锚点：${nextVolume ? `${nextVolume.title} - ${compactText(nextVolume.summary, 360)}` : '无'}`,
        '',
        '【章节连续锚点】',
        formatChapterAnchors(chapters, args.targetRange?.start, args.targetRange?.end, chapterOffset, args.targetRange?.ids),
        args.selectedNode.level === 2 ? [
            '',
            '【当前章节邻接】',
            `当前章：第${chapterIndex}章 ${args.selectedNode.title}`,
            `上一章：${previousChapter ? `${previousChapter.title} - ${compactText(previousChapter.summary || previousChapter.custom_requirements, 220)}` : '无'}`,
            `下一章：${nextChapter ? `${nextChapter.title} - ${compactText(nextChapter.summary || nextChapter.custom_requirements, 220)}` : '无'}`,
        ].join('\n') : '',
        '',
        '【知识库摘要】',
        formatKnowledgeContext(args.knowledgeEntries || []),
    ].filter(Boolean).join('\n');
}

function buildChapterCustomRequirements(generated: ChapterSummaryUpdate, existing = ''): string {
    const lines = existing.trim() ? existing.trim().split('\n') : [];
    const fields = [
        ['章节功能', generated?.scene_function],
        ['章尾钩子', generated?.ending_hook],
        ['连续性说明', generated?.continuity_note],
    ];
    fields.forEach(([label, value]) => {
        const text = textValue(value);
        if (text) lines.push(`${label}：${text}`);
    });
    const forbiddenMoves = textArray(generated?.forbidden_moves);
    if (forbiddenMoves.length > 0) lines.push(`本章禁写：${forbiddenMoves.join('；')}`);
    return Array.from(new Set(lines)).join('\n');
}

function getVolumeWorkflowState(outline: OutlineNode[], selectedNode?: OutlineNode | null) {
    if (!selectedNode || selectedNode.level !== 1) return null;
    const volumeIndex = outline.findIndex(volume => volume.id === selectedNode.id);
    const chapters = selectedNode.children?.filter(child => child.level === 2) || [];
    const hasVolumeSummary = Boolean(selectedNode.summary?.trim());
    const chaptersWithSummaries = chapters.filter(chapter => chapter.summary?.trim()).length;
    const generatedTitlePattern = /^第[0-9一二三四五六七八九十百千万零〇]+章/;
    const chaptersWithCustomTitles = chapters.filter(chapter => chapter.title?.trim() && !generatedTitlePattern.test(chapter.title.trim())).length;
    const previousMissing = outline
        .slice(0, Math.max(0, volumeIndex))
        .filter(volume => !volume.summary?.trim())
        .map((volume, index) => `第${index + 1}卷《${volume.title}》`);

    const nextStep = !hasVolumeSummary
        ? '下一步：先点“深化卷纲”，把本卷职责、开局、中段、高潮、卷尾交接定下来。'
        : chapters.length > 0 && chaptersWithSummaries < chapters.length
            ? '下一步：点“批量章纲”，按当前卷路线连续生成每章剧情。'
            : chapters.length > 0 && chaptersWithCustomTitles < chapters.length
                ? '下一步：点“批量命名”，基于已确认章纲生成不重复章节名。'
                : '本卷已具备写作条件：建议人工快速复核卷尾交接后进入正文。';

    return {
        volumeIndex,
        chapters,
        hasVolumeSummary,
        chaptersWithSummaries,
        chaptersWithCustomTitles,
        previousMissing,
        nextStep,
    };
}

export function OutlineEditor() {
    const {
        projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl,
        llmDebugEnabled, llmLongContextEnabled, llmApiProtocol, llmMaxTokens, setActivePanel, setPendingChapterId,
    } = useAppStore(useShallow(state => ({
        projectPath: state.projectPath,
        llmProvider: state.llmProvider,
        llmEndpoint: state.llmEndpoint,
        llmApiKey: state.llmApiKey,
        llmModel: state.llmModel,
        llmProxyEnabled: state.llmProxyEnabled,
        llmProxyUrl: state.llmProxyUrl,
        llmDebugEnabled: state.llmDebugEnabled,
        llmLongContextEnabled: state.llmLongContextEnabled,
        llmApiProtocol: state.llmApiProtocol,
        llmMaxTokens: state.llmMaxTokens,
        setActivePanel: state.setActivePanel,
        setPendingChapterId: state.setPendingChapterId,
    })));
    const isMobile = useCompactLayout();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const [outline, setOutline] = useState<OutlineNode[]>([]);
    const [outlineMeta, setOutlineMeta] = useState<Omit<OutlineData, 'volumes'>>({ title: '小说大纲', total_target_chapters: 100 });
    const [projectTheme, setProjectTheme] = useState<ProjectThemeData | null>(null);
    const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
    const [isOutlineTreeOpen, setIsOutlineTreeOpen] = useState(() => !isMobile);
    const [loading, setLoading] = useState(false);
    const [saving, setSaving] = useState(false);

    // AI 辅助状态
    const [isGeneratingAI, setIsGeneratingAI] = useState(false);
    const [task, setTask] = useState<OutlineTask | null>(null);
    const [skipExistingSummaries, setSkipExistingSummaries] = useState(false);
    const isBatchGenerating = task !== null && task.running && task.kind === 'summary';
    const isBatchNaming = task !== null && task.running && task.kind === 'title';
    const busy = Boolean(isGeneratingAI || task?.running || saving);
    const activeJob = React.useRef<AbortController | null>(null);

    useEffect(() => {
        const paused = projectPath ? pausedBatch(projectPath) : null;
        setTask(paused);
        setIsGeneratingAI(false);
        setSelectedNodeId(paused?.volumeId ?? null);
        setOutline([]);
        setOutlineMeta({ title: '小说大纲', total_target_chapters: 100 });
        setProjectTheme(null);
        return () => {
            activeJob.current?.abort();
            activeJob.current = null;
        };
    }, [projectPath]);

    // 表单状态用于受控输入
    const [editedTitle, setEditedTitle] = useState('');
    const [editedSummary, setEditedSummary] = useState('');
    const [editedCustomReqs, setEditedCustomReqs] = useState('');

    const loadOutline = useCallback(async () => {
        if (!projectPath) return;
        setLoading(true);
        try {
            const res = await invoke<any>('load_outline', { projectPath });
            if (useAppStore.getState().projectPath !== projectPath) return;
            if (res.success && res.data !== 'null') {
                const data: OutlineData = JSON.parse(res.data);
                const { volumes, ...meta } = data;
                setOutlineMeta({ ...meta, title: meta.title || '小说大纲', total_target_chapters: meta.total_target_chapters || 100 });

                // 递归添加默认展开状态
                const addExpandState = (nodes: OutlineNode[]): OutlineNode[] => {
                    return nodes.map(n => ({
                        ...n,
                        isExpanded: n.level === 1, // 默认展开第一层 (卷)
                        children: n.children ? addExpandState(n.children) : []
                    }));
                };

                setOutline(addExpandState(volumes || []));

                setSelectedNodeId(previous => previous && validateAndGetSelectedNode(volumes || [], previous)
                    ? previous : volumes?.[0]?.id ?? null);
            } else {
                setOutline([]);
            }
        } catch (err) {
            console.error('加载大纲失败:', err);
        } finally {
            setLoading(false);
        }
    }, [projectPath]);

    const loadProjectTheme = useCallback(async () => {
        if (!projectPath) return;
        try {
            const res = await invoke<any>('load_project_theme', { projectPath });
            if (useAppStore.getState().projectPath !== projectPath) return;
            if (res.success && res.data && res.data !== 'null') {
                setProjectTheme(JSON.parse(res.data));
            } else {
                setProjectTheme(null);
            }
        } catch (err) {
            console.warn('加载项目圣经失败:', err);
            setProjectTheme(null);
        }
    }, [projectPath]);

    useEffect(() => {
        loadOutline();
        loadProjectTheme();
    }, [loadOutline, loadProjectTheme]);

    const selectedNode = React.useMemo(() => validateAndGetSelectedNode(outline, selectedNodeId), [outline, selectedNodeId]);
    const volumeWorkflowState = React.useMemo(() => getVolumeWorkflowState(outline, selectedNode), [outline, selectedNode]);
    const numbers = React.useMemo(() => chapterNumbers(outline), [outline]);
    const selectedChapterNumber = selectedNode ? numbers.get(selectedNode.id) || 0 : 0;
    const selectedDisplayTitle = selectedNode
        ? selectedNode.level === 2 && selectedChapterNumber > 0
            ? `第${selectedChapterNumber}章 ${selectedNode.title}`
            : selectedNode.title
        : '';
    const selectedNodeTypeLabel = selectedNode
        ? selectedNode.level === 1 ? '卷纲' : selectedNode.level === 2 ? '章纲' : '小节'
        : '未选择';

    const handleSelectNode = (nodeId: string) => {
        setSelectedNodeId(nodeId);
        if (isMobile) {
            setIsOutlineTreeOpen(false);
        }
    };

    // 同步选中的节点数据到编辑表单
    useEffect(() => {
        if (selectedNode) {
            setEditedTitle(selectedNode.title);
            setEditedSummary(selectedNode.summary || '');
            setEditedCustomReqs(selectedNode.custom_requirements || '');
        }
    }, [selectedNodeId, selectedNode?.title, selectedNode?.summary, selectedNode?.custom_requirements]);

    function validateAndGetSelectedNode(nodes: OutlineNode[], id: string | null): OutlineNode | null {
        if (!id) return null;
        for (const node of nodes) {
            if (node.id === id) return node;
            if (node.children) {
                const found = validateAndGetSelectedNode(node.children, id);
                if (found) return found;
            }
        }
        return null;
    }

    const getParentNode = (nodes: OutlineNode[], id?: string, parent?: OutlineNode): OutlineNode | null => {
        if (!id) return null;
        for (const node of nodes) {
            if (node.id === id) return parent || null;
            if (node.children) {
                const found = getParentNode(node.children, id, node);
                if (found) return found;
            }
        }
        return null;
    };

    const loadOutlineKnowledgeContext = async (): Promise<KnowledgeEntry[]> => {
        if (!projectPath) return [];
        // The backend reads the complete knowledge file even when filtering.
        // Fetch once and select relevant categories when formatting the prompt.
        return invoke<KnowledgeEntry[]>('list_knowledge_entries', { projectPath, category: null });
    };

    const isActive = (signal: AbortSignal) => !signal.aborted
        && useAppStore.getState().projectPath === projectPath
        && useAppStore.getState().activePanel === 'outline';

    // Only previews consume events. A command's own result is authoritative
    // even when Tauri delivers a final event late or the stream fails.
    const requestOutline = async (
        signal: AbortSignal, prompt: string, kind: OutlineBatchKind | 'draft',
    ): Promise<string> => {
        const requestId = createStreamRequestId(`outline-${kind}`);
        let preview = '';
        let frame: number | undefined;
        let closed = false;
        const unlisten = kind === 'draft' ? await listen<unknown>('chat-token', event => {
            const token = correlatedStreamPayload(event.payload, requestId);
            if (!closed && isActive(signal) && token) {
                preview += token;
                if (frame === undefined) {
                    frame = requestAnimationFrame(() => {
                        frame = undefined;
                        if (!closed && isActive(signal)) setEditedSummary(preview.split('```')[0]);
                    });
                }
            }
        }) : null;
        if (unlisten) {
            if (signal.aborted) unlisten();
            else signal.addEventListener('abort', unlisten, { once: true });
        }
        const cancelRequest = () => { void cancelAgentWrite(requestId); };
        signal.addEventListener('abort', cancelRequest, { once: true });
        try {
            if (!isActive(signal)) throw new Error('大纲任务已停止');
            const response = await invoke<GenericResult>('chat_stream', {
                requestId,
                emitContent: kind === 'draft',
                projectPath,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                llmApiProtocol,
                messages: [
                    ...(kind === 'draft' ? [] : [{ role: 'system', content: '严格按任务返回单个完整 JSON 数组。保留原始章节 ID 和数字章号。' }]),
                    { role: 'user', content: prompt },
                ],
                temperature: kind === 'title' ? 0.8 : 0.7,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
            });
            if (!isActive(signal)) throw new Error('大纲任务已停止');
            if (!response.success || !response.data?.trim()) throw new Error(response.error || '模型没有返回有效内容');
            return response.data;
        } finally {
            signal.removeEventListener('abort', cancelRequest);
            closed = true;
            if (frame !== undefined) cancelAnimationFrame(frame);
            if (unlisten && !signal.aborted) {
                signal.removeEventListener('abort', unlisten);
                unlisten();
            }
        }
    };

    const handleDraft = async (deepen: boolean) => {
        if (!llmApiKey) {
            showToast('请先配置大模型 API Key', 'warning');
            return;
        }
        if (!selectedNode || !projectPath || busy || activeJob.current) return;
        const job = new AbortController();
        activeJob.current = job;
        setIsGeneratingAI(true);
        try {
            const knowledgeEntries = await loadOutlineKnowledgeContext();
            const contextPack = buildOutlineContextPack({
                theme: projectTheme,
                outlineTitle: outlineMeta.title,
                outlineTargetChapters: outlineMeta.total_target_chapters,
                outline,
                selectedNode,
                draftSummary: editedSummary,
                draftCustomRequirements: editedCustomReqs,
                knowledgeEntries,
            });

            let prompt = `你是一个专业的小说大纲策划。请基于下方“大纲上下文包”扩写选中节点，必须保持全书主线、分卷交接、前后章节因果连续。`;
            if (selectedNode.level === 1) {
                prompt += `\n目标：细化第${Math.max(1, outline.findIndex(v => v.id === selectedNode.id) + 1)}卷《${selectedNode.title}》的详细剧情概述（约500字），必须写清本卷职责、开局状态、中段转折、高潮、卷尾交接。`;
            } else if (selectedNode.level === 2) {
                prompt += `\n目标：扩写章节《${selectedNode.title}》的具体剧情事件、出场人物、场景转换、章节功能和章尾钩子。不得脱离上一章因果，不得提前解决后续卷/后续章的矛盾。`;
            } else {
                prompt += `\n目标：扩写当前细分节点《${selectedNode.title}》，保持与父级大纲和上下文一致。`;
            }

            prompt += `\n\n${contextPack}\n\n请直接输出可放入大纲编辑框的正文，不要寒暄。\n请在最后附带一段知识库提取 JSON，用 \`\`\`json 块包裹，键名为 new_characters, new_relationships, new_factions, new_system_rules, new_locations, new_items, new_historical_events, new_worldview_elements，值为包含 name 和 description 的对象数组。JSON 必须合法。`;

            if (deepen) {
                prompt = `你是一个顶级小说架构师。当前正在深化第 ${outline.findIndex(v => v.id === selectedNode.id) + 1} 卷《${selectedNode.title}》。

${contextPack}

连续性硬规则：
- 先继承【前序卷已确认结论】，不得改写、忽略或重置前序卷已经成立的人物关系、矛盾代价、伏笔状态和卷尾处境。
- 当前卷必须明确回答“从上一卷怎么接进来、这一卷如何升级矛盾、把什么问题交给下一卷”。
- 后续卷只是远期锚点，当前卷可以埋线和推进压力，但不得提前解决后续卷核心矛盾、提前揭秘终局答案或消耗最终高潮。
- 如果前序卷仍是“待补充”，必须保守承接分卷路线图，避免新增会污染后续全书结构的大设定。

请重写本卷卷纲，必须按以下小标题输出：
【本卷职责】
【开局状态】
【中段转折】
【高潮事件】
【卷尾交接】
【角色弧线】
【连续性检查】
【不能改写】

要求：本卷必须服务全书主线；必须承接上一卷并把压力交给下一卷；不得把后续卷的终局矛盾提前解决；不得新增会推翻项目圣经的设定。
请在最后，附带一段 JSON 格式的知识库提取，格式必须是纯 JSON，且按以下键名：
{
  "new_characters": [{"name": "名字", "description": "身份描述"}],
  "new_relationships": [{"name": "核心关系", "description": "敌对/师徒等"}],
  "new_factions": [{"name": "门派/势力名", "description": "背景"}],
  "new_system_rules": [{"name": "体系法则", "description": "解释"}],
  "new_locations": [{"name": "地点名", "description": "风貌"}],
  "new_items": [{"name": "物品名", "description": "功效"}],
  "new_historical_events": [{"name": "历史事件", "description": "发生的事"}],
  "new_worldview_elements": [{"name": "世界观", "description": "规则"}]
}
前面可以自由描写大纲，最后用 \`\`\`json 块包裹你的知识提取。`;
            }
            const response = await requestOutline(job.signal, prompt, 'draft');
            if (!isActive(job.signal)) return;
            const draft = response.split(/```json/i)[0].trim();
            if (!draft) throw new Error('未找到大纲正文');
            setEditedSummary(draft);
            await extractAndSaveKnowledge(response, job.signal);
            if (isActive(job.signal)) showToast(deepen ? '卷纲深化完成，请检查后保存' : '细节扩写完成，请检查后保存', 'success');
        } catch (err) {
            if (isActive(job.signal)) {
                setEditedSummary(editedSummary);
                showToast(`生成失败，原稿已保留：${String(err)}`, 'error');
            }
        } finally {
            if (activeJob.current === job) {
                setIsGeneratingAI(false);
                activeJob.current = null;
            }
        }
    };

    const extractAndSaveKnowledge = async (text: string, signal: AbortSignal) => {
        if (!projectPath) return;
        const match = text.match(/```json\s*([\s\S]*?)\s*```/i) || text.match(/{[\s\S]*"new_characters"[\s\S]*}/);
        if (!match) return;
        try {
            const data = JSON.parse(match[1] || match[0]);

            // 封装一个小的通用存库方法
            const saveEntities = async (arr: any[], category: string) => {
                if (!Array.isArray(arr)) return;
                for (const item of arr) {
                    if (!isActive(signal)) return;
                    if (item.name) {
                        await invoke('add_knowledge_entry', {
                            projectPath,
                            category,
                            name: item.name,
                            description: item.description || '',
                            attributes: {}
                        });
                    }
                }
            };

            await saveEntities(data.new_characters, 'character');
            await saveEntities(data.new_relationships, 'relationship');
            await saveEntities(data.new_factions, 'faction');
            await saveEntities(data.new_system_rules, 'system_rule');
            await saveEntities(data.new_locations, 'location');
            await saveEntities(data.new_items, 'item');
            await saveEntities(data.new_historical_events, 'event');
            await saveEntities(data.new_worldview_elements, 'world');
        } catch {
            if (isActive(signal)) showToast('知识库条目未能全部提取或写入，请核对。', 'warning');
        }
    };

    const handleBatch = async (kind: OutlineBatchKind, retry?: OutlineTask) => {
        if (!projectPath || !selectedNode || selectedNode.level !== 1 || busy || activeJob.current) return;
        if (!llmApiKey) {
            showToast('请先配置模型 Key', 'warning');
            return;
        }
        const chapters = (selectedNode.children || []).filter(node => node.level === 2).map(node => ({ ...node }));
        if (!chapters.length) {
            showToast('该卷下没有章节，请先添加章节', 'warning');
            return;
        }
        const chapterOffset = getVolumeChapterOffset(outline, selectedNode.id);
        const retryTargets = retry ? [...retry.failed, ...retry.pending] : [];
        const retryIds = retry ? new Set(retryTargets.map(target => target.chapterId)) : null;
        let targets: OutlineGenerationTarget[] = chapters.flatMap((child, i) => {
            if (retryIds ? !retryIds.has(child.id) : kind === 'summary' && skipExistingSummaries && child.summary?.trim()) return [];
            return [{ chapterId: child.id, chapterIndex: chapterOffset + i + 1 }];
        });
        if (retry && (retry.volumeId !== selectedNode.id || retryTargets.length !== targets.length
            || targets.some((target, i) => retryTargets[i].chapterId !== target.chapterId || retryTargets[i].chapterIndex !== target.chapterIndex))) {
            showToast('大纲结构已更改，请核对目标章节后重新生成', 'warning');
            return;
        }
        if (!targets.length) {
            showToast('所有章节已有摘要，无需生成', 'info');
            return;
        }
        if (kind === 'title' && !chapters.some(chapter => chapter.summary?.trim())) {
            showToast('请先生成章纲摘要，再命名章节', 'warning');
            return;
        }
        const job = new AbortController();
        activeJob.current = job;
        const currentJob = () => activeJob.current === job && useAppStore.getState().projectPath === projectPath
            && useAppStore.getState().activePanel === 'outline';
        const active = () => currentJob() && !job.signal.aborted;
        const updateProgress = (progress: OutlineBatchResult, running = true) => {
            const previous = retry?.current ?? 0;
            if (!currentJob()) return;
            const next = {
                ...progress,
                current: previous + progress.current,
                total: previous + progress.total,
                kind,
                volumeId: selectedNode.id,
                running,
            };
            setTask(next);
            if (!running) rememberBatch(projectPath, next.current < next.total ? next : null);
        };
        updateProgress({ current: 0, total: targets.length, failed: [], pending: targets });

        try {
            if (kind === 'title') {
                const files = await invoke<ChapterEntry[]>('list_chapters', { projectPath });
                if (!currentJob()) return;
                const folder = volumeFolder(selectedNode.title).toLowerCase();
                const existing = new Set(files.filter(file => file.volume.toLowerCase() === folder)
                    .map(file => file.filename.toLowerCase()));
                const count = targets.length;
                targets = targets.filter(target => !existing.has(chapterFilename(chapters[target.chapterIndex - chapterOffset - 1].title).toLowerCase()));
                if (!targets.length) {
                    setTask(null);
                    rememberBatch(projectPath, null);
                    showToast('目标章节均已有正文，已跳过命名', 'info');
                    return;
                }
                if (count !== targets.length) showToast('已跳过 ' + (count - targets.length) + ' 个已有正文的章节', 'info');
                updateProgress({ current: 0, total: targets.length, failed: [], pending: targets });
            }
            const knowledgeEntries = kind === 'summary' ? await loadOutlineKnowledgeContext() : [];
            const size = outlineBatchSize(kind, normalizeMaxTokens(llmMaxTokens), Boolean(retry));
            const byId = new Map(chapters.map(chapter => [chapter.id, chapter]));
            const expected = (id: string) => {
                const current = byId.get(id)!;
                return { expected_title: current.title, expected_summary: current.summary || '' };
            };
            const prepare = async (batch: OutlineGenerationTarget[]) => {
                const startIndex = batch[0].chapterIndex;
                const endIndex = batch[batch.length - 1].chapterIndex;
                const batchTargets = batch.map(target => ({
                    child: byId.get(target.chapterId)!,
                    index: target.chapterIndex,
                }));

                if (kind === 'summary') {
                    const contextPack = buildOutlineContextPack({
                        theme: projectTheme,
                        outlineTitle: outlineMeta.title,
                        outlineTargetChapters: outlineMeta.total_target_chapters,
                        outline,
                        selectedNode: { ...selectedNode, children: chapters },
                        draftSummary: editedSummary,
                        draftCustomRequirements: editedCustomReqs,
                        knowledgeEntries,
                        targetRange: { start: startIndex, end: endIndex, ids: new Set(batch.map(target => target.chapterId)) },
                    });
                    const formatAnchor = (chapter: OutlineNode) =>
                        `第${numbers.get(chapter.id)}章 ${chapter.title}: ${compactText(chapter.summary, 180)}`;
                    const previousSummariesContext = chapters.slice(0, startIndex - chapterOffset - 1)
                        .filter(chapter => chapter.summary?.trim()).slice(-5).map(formatAnchor).join('\n');
                    const nextAnchorsContext = chapters.slice(endIndex - chapterOffset)
                        .filter(chapter => chapter.summary?.trim()).slice(0, 3).map(formatAnchor).join('\n');
                    const targetList = batchTargets.map(({ child, index }) =>
                        `chapter_id=${JSON.stringify(child.id)}\n第${index}章 ${child.title}\n已有约束：${compactText(child.custom_requirements || '无', 220)}\n当前摘要：${compactText(child.summary || '待生成', 160)}`
                    ).join('\n\n');
                    const prompt = `作为小说策划，请根据“大纲上下文包”为目标章节生成连续章纲。

${contextPack}

【连续性硬规则】
1. 本批章节必须继承【分卷连续性上下文】中的前序卷结论，不能把已发生的卷尾处境重置成无事发生。
2. 本批章节必须服务当前卷卷纲，不得越权解决后续卷远期锚点里的核心矛盾。
3. 每章都要有“上一章结果 -> 本章行动/冲突 -> 下一章压力”的因果链，禁止流水账式并列事件。
4. 如果目标章节处在本卷开头，必须承接上一卷卷尾；如果处在本卷结尾，必须留下下一卷交接钩子。

【已确认前序章纲】
${previousSummariesContext || '（本批前没有已确认摘要，请从本卷开局状态自然推进）'}

【后续锚点】
${nextAnchorsContext || '（后续暂无已确认锚点，请以本卷卷尾交接为远期方向）'}

【本批目标章节】
${targetList}

你必须且只能返回一个纯 JSON 数组，禁止输出任何解释、标题、代码围栏或额外文字。
数组必须恰好包含 ${batch.length} 个对象，每个对象的字段如下：
- chapter_id: 必须原样返回上面目标章节的 chapter_id
- chapter_index: 章节序号（必须对应上面目标章节的真实序号）
- summary: 本章剧情摘要（string）
- key_events: 关键事件列表（string[]）
- characters_involved: 出场人物列表（string[]）
- scene_function: 本章在本卷中的功能（string）
- ending_hook: 本章结尾承接下一章的钩子（string）
- continuity_note: 与前后章的因果衔接说明（string）
- forbidden_moves: 本章禁止写偏的事项（string[]）

JSON 字段名与值使用英文双引号，中文标点保持原样。
示例（仅展示格式，请生成完整 ${batch.length} 个）：
[{"chapter_id":${JSON.stringify(batch[0].chapterId)},"chapter_index":${startIndex},"summary":"剧情...","key_events":["事件"],"characters_involved":["人物"],"scene_function":"承接上一章并引出新线索","ending_hook":"新的危机逼近","continuity_note":"紧接上一章结果推进","forbidden_moves":["不能跳过上一章代价"]}]`;
                    const raw = await requestOutline(job.signal, prompt, kind);
                    const updates = parseChapterSummaryUpdates(raw, batch).map(generated => ({
                        ...expected(generated.chapter_id),
                        chapter_id: generated.chapter_id,
                        chapter_index: generated.chapter_index,
                        summary: generated.summary,
                        key_events: generated.key_events,
                        characters_involved: generated.characters_involved,
                        custom_requirements: buildChapterCustomRequirements(generated, byId.get(generated.chapter_id)?.custom_requirements),
                    }));
                    return async () => {
                        if (!active()) throw new Error('大纲任务已停止');
                        const result = await invoke<GenericResult>('batch_update_chapter_summaries', { projectPath, updates });
                        if (!result.success) throw new Error(result.error || '章纲保存失败');
                        for (const update of updates) {
                            const chapter = byId.get(update.chapter_id)!;
                            chapter.summary = update.summary;
                            chapter.custom_requirements = update.custom_requirements;
                        }
                    };
                } else {
                    // Naming needs local summaries and stylistic context, not the entire project bible.
                    const targetIds = new Set(batch.map(target => target.chapterId));
                    const usedTitles = new Set(chapters.filter(c => !targetIds.has(c.id)).map(c => c.title?.trim()).filter(Boolean));
                    const chapterList = batchTargets.map(({ child, index }) =>
                        `chapter_id=${JSON.stringify(child.id)} 第${index}章 ${child.title}：${compactText(child.summary || child.custom_requirements || '暂无摘要', 420)}`
                    ).join('\n');
                    const prompt = `请为小说《${outlineMeta.title}》的《${selectedNode.title}》卷生成 4~10 字、不剧透且不重复的章节标题。
类型：${projectTheme?.genre || '未设定'}。卷概要：${compactText(editedSummary, 350)}
邻章标题：${chapters[startIndex - chapterOffset - 2]?.title || '卷首'}、${chapters[endIndex - chapterOffset]?.title || '卷尾'}
本卷已有标题，禁止重复：${[...usedTitles].join('、') || '无'}
【目标章节】
${chapterList}
只返回纯 JSON 数组，恰好 ${batch.length} 项。原样返回每章的 chapter_id 及真实数字章号 chapter_index，禁止按位置重编号。
示例：[{"chapter_id":${JSON.stringify(batch[0].chapterId)},"chapter_index":${startIndex},"title":"龙墟之下"}]`;
                    const raw = await requestOutline(job.signal, prompt, kind);
                    const proposals = parseChapterTitleUpdates(raw, batch);
                    return async () => {
                        // Recheck after earlier batches commit, even when responses arrive out of order.
                        const taken = new Set(chapters.filter(c => !targetIds.has(c.id))
                            .map(c => chapterFilename(c.title.trim()).toLowerCase()));
                        const updates = proposals.map(update => {
                            const title = update.title;
                            if (!title || taken.has(chapterFilename(title).toLowerCase())) throw new Error(`第 ${update.chapter_index} 章标题为空或重复`);
                            taken.add(chapterFilename(title).toLowerCase());
                            return { ...expected(update.chapter_id), ...update, title };
                        });
                        if (!active()) throw new Error('大纲任务已停止');
                        const result = await invoke<GenericResult>('batch_update_chapter_titles', { projectPath, updates });
                        if (!result.success) throw new Error(result.error || '章名保存失败');
                        for (const update of updates) byId.get(update.chapter_id)!.title = update.title;
                    };
                }
            };
            if (!currentJob()) return;
            rememberBatch(projectPath, null);
            const result = await runOutlineBatches(targets, size, prepare, updateProgress, active, kind);
            if (!currentJob()) return;
            await loadOutline();
            if (!currentJob()) return;
            updateProgress(result, false);
            if (result.pending.length && !result.failed.length) {
                showToast('已暂停，未保存的章节可稍后继续。', 'info');
            } else if (result.failed.length) {
                showToast(`本次已保存 ${result.current}/${result.total} 章，任务暂停，可重试未保存章节`, 'warning');
            } else {
                showToast(`已保存 ${result.current} 个${kind === 'summary' ? '章纲' : '章名'}`, 'success');
            }
        } catch (err) {
            if (currentJob()) {
                updateProgress({ current: 0, total: targets.length, failed: [], pending: targets, error: String(err) }, false);
                showToast('批量生成失败，请核对后重试。', 'error');
            }
        } finally {
            // Stop any prefetched request after a failed earlier batch.
            job.abort();
            if (activeJob.current === job) activeJob.current = null;
        }
    };

    const toggleExpand = (e: React.MouseEvent, nodeId: string) => {
        e.stopPropagation();
        const updateExpanded = (nodes: OutlineNode[]): OutlineNode[] => {
            return nodes.map(node => {
                if (node.id === nodeId) {
                    return { ...node, isExpanded: !node.isExpanded };
                }
                if (node.children) {
                    return { ...node, children: updateExpanded(node.children) };
                }
                return node;
            });
        };
        setOutline(updateExpanded(outline));
    };

    const handleSaveNode = async () => {
        if (!projectPath || !selectedNode) return;
        setSaving(true);
        try {
            const res = await invoke<any>('update_outline_node', {
                projectPath,
                nodeId: selectedNode.id,
                expectedTitle: selectedNode.title,
                expectedSummary: selectedNode.summary || '',
                title: editedTitle,
                summary: editedSummary,
                customRequirements: editedCustomReqs
            });

            if (res.success) {
                // 本地更新 state 避免全量刷新闪烁
                const updateNode = (nodes: OutlineNode[]): OutlineNode[] => {
                    return nodes.map(n => {
                        if (n.id === selectedNode.id) {
                            return { ...n, title: editedTitle, summary: editedSummary, custom_requirements: editedCustomReqs };
                        }
                        if (n.children) {
                            return { ...n, children: updateNode(n.children) };
                        }
                        return n;
                    });
                };
                setOutline(updateNode(outline));
                showToast('大纲节点已保存', 'success');
            } else {
                showToast(`保存失败：${res.error || '后端未返回成功状态'}`, 'error');
            }
        } catch (err) {
            console.error('保存节点失败:', err);
            showToast(`保存失败：${String(err)}`, 'error');
        } finally {
            setSaving(false);
        }
    };

    const saveFullOutline = async (newOutline: OutlineNode[]) => {
        if (!projectPath) return false;
        setSaving(true);
        try {
            const data: OutlineData = {
                ...outlineMeta,
                title: outlineMeta.title || projectTheme?.title || '小说大纲',
                total_target_chapters: outlineMeta.total_target_chapters || 100,
                volumes: newOutline.map(v => {
                    const cleanNode = (node: OutlineNode): OutlineNode => {
                        const { isExpanded, ...rest } = node;
                        return { ...rest, children: rest.children?.map(cleanNode) };
                    };
                    return cleanNode(v);
                })
            };
            const result = await invoke<GenericResult>('save_outline', {
                projectPath,
                outlineJson: JSON.stringify(data)
            });
            if (!result.success) throw new Error(result.error || '结构未保存');
            if (useAppStore.getState().projectPath !== projectPath) return false;
            setOutline(newOutline);
            showToast('大纲结构已保存', 'success');
            return true;
        } catch (err) {
            console.error('保存大纲树失败:', err);
            showToast(`保存大纲结构失败：${String(err)}`, 'error');
            return false;
        } finally {
            setSaving(false);
        }
    };

    const handleAddVolume = async () => {
        const volumes = new Set(outline.map(node => node.title));
        let number = outline.length + 1;
        while (volumes.has('第 ' + number + ' 卷')) number++;
        const newVol: OutlineNode = {
            id: crypto.randomUUID(),
            level: 1,
            title: `第 ${number} 卷`,
            summary: '',
            status: 'not_started',
            key_events: [],
            characters_involved: [],
            children: [],
            isExpanded: true
        };
        const newOutline = [...outline, newVol];
        if (!await saveFullOutline(newOutline)) return;
        setSelectedNodeId(newVol.id);
        if (isMobile) setIsOutlineTreeOpen(false);
    };

    const handleAddChildNode = async () => {
        if (!selectedNode || selectedNode.level >= 3) return;

        const newLevel = selectedNode.level + 1;
        const base = newLevel === 2 ? '新章节' : '新小节';
        const siblings = new Set(selectedNode.children?.map(node => node.title));
        let newTitle = base;
        for (let suffix = 2; siblings.has(newTitle); suffix++) newTitle = base + ' ' + suffix;

        const newNode: OutlineNode = {
            id: crypto.randomUUID(),
            level: newLevel,
            title: newTitle,
            summary: '',
            status: 'not_started',
            key_events: [],
            characters_involved: [],
            children: []
        };

        const addChildRecursive = (nodes: OutlineNode[]): OutlineNode[] => {
            return nodes.map(n => {
                if (n.id === selectedNode.id) {
                    return {
                        ...n,
                        isExpanded: true,
                        children: [...(n.children || []), newNode]
                    };
                }
                if (n.children) {
                    return { ...n, children: addChildRecursive(n.children) };
                }
                return n;
            });
        };

        const newOutline = addChildRecursive(outline);
        if (!await saveFullOutline(newOutline)) return;
        setSelectedNodeId(newNode.id);
        if (isMobile) setIsOutlineTreeOpen(false);
    };

    const handleDeleteNode = async () => {
        if (!selectedNode) return;
        const confirmed = await appConfirm({
            title: '删除大纲节点',
            message: `确定要删除「${selectedNode.title}」及其所有子节点吗？`,
            details: ['删除后需要手动重新添加相关卷纲或章纲。'],
            variant: 'warning',
            confirmText: '删除',
        });
        if (!confirmed) return;

        const deleteRecursive = (nodes: OutlineNode[]): OutlineNode[] => {
            return nodes
                .filter(n => n.id !== selectedNode.id)
                .map(n => ({
                    ...n,
                    children: n.children ? deleteRecursive(n.children) : []
                }));
        };

        const newOutline = deleteRecursive(outline);
        if (!await saveFullOutline(newOutline)) return;
        setSelectedNodeId(null);
        if (isMobile) setIsOutlineTreeOpen(true);
    };

    // 递归渲染的大纲树组件
    const renderTree = (nodes: OutlineNode[]) => {
        return nodes.map((node) => {
            const chapNumber = numbers.get(node.id) || 0;
            const displayTitle = node.level === 2 && chapNumber > 0 ? `第${chapNumber}章 ${node.title}` : node.title;
            return (
                <div key={node.id} className="w-full">
                    <button
                        disabled={busy}
                        onClick={() => handleSelectNode(node.id)}
                        className={cn(
                            "w-full text-left flex items-center px-2 py-2.5 rounded-lg transition-colors group cursor-pointer",
                            isMobile && "min-h-11",
                            selectedNodeId === node.id
                                ? "bg-primary/10 text-primary font-medium border border-primary/20 shadow-sm"
                                : "hover:bg-muted text-foreground/80 hover:text-foreground border border-transparent"
                        )}
                    >
                        <GripVertical className="w-4 h-4 mr-1 text-muted-foreground opacity-0 group-hover:opacity-50 transition-opacity cursor-grab" />

                        <span
                            onClick={(e) => {
                                if (node.children && node.children.length > 0) toggleExpand(e, node.id);
                            }}
                            className={cn(
                                "w-5 h-5 flex items-center justify-center mr-1 text-muted-foreground",
                                (node.children && node.children.length > 0) ? "cursor-pointer hover:text-foreground hover:bg-muted rounded" : ""
                            )}
                        >
                            {node.children && node.children.length > 0 ? (
                                <CornerDownRight className={cn("w-3.5 h-3.5 transition-transform", node.isExpanded ? "rotate-90" : "")} />
                            ) : (
                                <span className="w-1.5 h-1.5 rounded-full bg-border inline-block" />
                            )}
                        </span>

                        <span className={cn(
                            "truncate font-medium flex-1",
                            node.level === 1 ? "text-[15px]" : "text-sm",
                            selectedNodeId === node.id ? "text-primary" : ""
                        )}>
                            {displayTitle}
                        </span>

                        {/* 状态标签 */}
                        {node.status === 'completed' && (
                            <span className="px-1.5 py-0.5 bg-green-500/15 text-green-500 text-[10px] font-bold rounded-md mr-1 shrink-0">已完成</span>
                        )}
                        {node.status === 'in_progress' && (
                            <span className="px-1.5 py-0.5 bg-blue-500/15 text-blue-500 text-[10px] font-bold rounded-md mr-1 shrink-0">进行中</span>
                        )}
                        {node.status === 'not_started' && node.level === 2 && (
                            <span className="px-1.5 py-0.5 bg-muted text-muted-foreground text-[10px] font-bold rounded-md mr-1 shrink-0">未开始</span>
                        )}
                    </button>

                    {/* 递归渲染子节点 */}
                    {node.isExpanded && node.children && node.children.length > 0 && (
                        <motion.div
                            initial={{ opacity: 0, height: 0 }}
                            animate={{ opacity: 1, height: 'auto' }}
                            className="ml-6 pl-2 border-l border-border/60 mt-1 space-y-1"
                        >
                            {renderTree(node.children)}
                        </motion.div>
                    )}
                </div>
            );
        });
    };

    // Streaming a draft should not rebuild thousands of directory rows.
    const tree = React.useMemo(() => (
        !isMobile || isOutlineTreeOpen ? renderTree(outline) : null
    ), [isMobile, isOutlineTreeOpen, outline, selectedNodeId, busy, numbers]);

    if (!projectPath) {
        return (
            <div className="flex flex-col items-center justify-center h-full text-muted-foreground">
                <Package className="w-16 h-16 mb-4 opacity-30" />
                <p className="text-lg">请先加载一个小说项目</p>
                <p className="text-sm mt-2 opacity-60">在「项目管理」页面中输入项目路径</p>
            </div>
        );
    }

    return (
        <div className={cn("h-full flex flex-col gap-4 min-h-0", isMobile && "overflow-y-auto pb-3")}>
            {task && (task.running || (task.current < task.total && task.volumeId === selectedNodeId)) && (
                <div role="status" className="glass-panel rounded-2xl p-3 flex flex-wrap items-center gap-3 shrink-0 border border-primary/20">
                    {task.running && <Loader2 className="w-5 h-5 text-primary animate-spin shrink-0" />}
                    <div className="min-w-0 flex-1 basis-48">
                        <div className="flex flex-wrap justify-between text-sm font-medium mb-1">
                            <span>{task.kind === 'summary' ? '批量章纲' : '批量命名'} · {task.running ? '生成中' : '已暂停'}</span>
                            <span className="text-primary">已保存 {task.current}/{task.total} 章</span>
                        </div>
                        <progress className="w-full h-2 accent-primary" max={task.total} value={task.current} aria-label="已保存章节" />
                        {!task.running && (
                            <div className="mt-1 text-xs leading-relaxed text-amber-600 dark:text-amber-400 break-words">
                                <p>{task.failed.length > 0 && <>失败 {task.failed.length} 章（第 {task.failed.map(target => target.chapterIndex).join('、')} 章），</>}待处理 {task.pending.length} 章</p>
                                <p className="max-h-20 overflow-auto">{task.error}</p>
                            </div>
                        )}
                    </div>
                    {task.running ? (
                        <button onClick={() => activeJob.current?.abort()}
                            className="min-h-[44px] min-w-[44px] shrink-0 px-3 text-sm text-primary">暂停</button>
                    ) : (
                        <div className="flex items-center gap-1">
                            <button disabled={busy} onClick={() => handleBatch(task.kind, task)}
                                className="min-h-11 px-3 py-2 rounded-xl text-sm font-medium bg-primary text-primary-foreground disabled:opacity-50">
                                {task.failed.length ? '重试并继续' : '继续生成'}
                            </button>
                            <button disabled={busy} aria-label="清除暂停记录" className="min-h-11 min-w-11 grid place-items-center"
                                onClick={() => { rememberBatch(projectPath, null); setTask(null); }}>
                                <X className="h-4 w-4" />
                            </button>
                        </div>
                    )}
                </div>
            )}

            {isMobile && (
                <div className="glass-panel rounded-2xl border border-border/50 p-3 flex items-center gap-3 shrink-0">
                    <button
                        onClick={() => setIsOutlineTreeOpen(open => !open)}
                        aria-expanded={isOutlineTreeOpen}
                        className="min-h-11 px-3 rounded-xl bg-primary/10 text-primary border border-primary/20 text-xs font-bold flex items-center gap-2 shrink-0"
                    >
                        <FileText className="w-4 h-4" />
                        {isOutlineTreeOpen ? '收起目录' : '大纲目录'}
                    </button>
                    <div className="min-w-0 flex-1">
                        <div className="text-[10px] uppercase tracking-widest text-muted-foreground font-bold">
                            {selectedNodeTypeLabel}
                        </div>
                        <div className="text-sm font-semibold truncate">
                            {selectedDisplayTitle || '选择一个卷或章节'}
                        </div>
                    </div>
                </div>
            )}

            <div className={cn("flex-1 min-h-0", isMobile ? "flex flex-col gap-3" : "flex space-x-6")}>
            {/* 左侧大纲树容器 */}
            {(!isMobile || isOutlineTreeOpen) && (
            <div className={cn(
                "flex flex-col glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg shrink-0",
                isMobile ? "w-full max-h-[55vh]" : "w-80 h-full"
            )}>
                <div className="p-4 border-b border-border/50 bg-muted/20 flex justify-between items-center gap-3 shrink-0">
                    <h3 className="font-semibold text-foreground flex items-center">
                        <FileText className="w-4 h-4 mr-2 text-primary" />
                        结构大纲
                    </h3>
                    <div className="flex space-x-1">
                        <button
                            onClick={handleAddVolume}
                            disabled={busy}
                            className="grid place-items-center min-w-11 min-h-11 rounded-md hover:bg-muted text-muted-foreground transition-colors disabled:opacity-50"
                            title="添加新卷"
                        >
                            {saving ? <Loader2 className="w-4 h-4 animate-spin" /> : <Plus className="w-4 h-4" />}
                        </button>
                        {isMobile && (
                            <button
                                onClick={() => setIsOutlineTreeOpen(false)}
                                className="grid place-items-center min-w-11 min-h-11 rounded-md hover:bg-muted text-muted-foreground transition-colors"
                                title="收起目录"
                            >
                                <X className="w-4 h-4" />
                            </button>
                        )}
                    </div>
                </div>

                <div className="flex-1 overflow-y-auto p-3 space-y-1 no-scrollbar relative">
                    {loading ? (
                        <div className="absolute inset-0 flex items-center justify-center">
                            <Loader2 className="w-6 h-6 animate-spin text-muted-foreground" />
                        </div>
                    ) : outline.length > 0 ? (
                        tree
                    ) : (
                        <div className="pt-20 text-center text-muted-foreground text-sm">
                            <p>暂无大纲数据</p>
                            <button
                                onClick={handleAddVolume}
                                disabled={busy}
                                className="mt-4 text-primary hover:underline flex items-center justify-center mx-auto disabled:opacity-50"
                            >
                                {saving ? <Loader2 className="w-4 h-4 mr-1 animate-spin" /> : <Plus className="w-4 h-4 mr-1" />}
                                {saving ? '生成中...' : '生成初始大纲'}
                            </button>
                        </div>
                    )}
                </div>
            </div>
            )}

            {/* 右侧节点编辑容器 */}
            <div className={cn(
                "glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg flex flex-col items-center",
                isMobile ? "w-full min-h-[70vh] flex-none" : "flex-1 min-w-0 h-full"
            )}>
                {selectedNode ? (
                    <div className={cn(
                        "w-full max-w-3xl flex-1 flex flex-col overflow-y-auto no-scrollbar",
                        isMobile ? "p-4" : "p-8"
                    )}>
                        <div className={cn(
                            "flex flex-col justify-between border-b border-border/30",
                            isMobile ? "mb-5 pb-4 gap-3" : "sm:flex-row sm:items-center mb-8 pb-4 gap-4"
                        )}>
                            <div className="flex items-center space-x-3 shrink-0">
                                <span className="px-3 py-1 bg-primary/10 text-primary text-[10px] font-bold rounded-full uppercase tracking-widest border border-primary/20">
                                    {selectedNodeTypeLabel}
                                </span>
                            </div>

                            <div className={cn(
                                "flex flex-wrap items-center gap-2",
                                isMobile ? "w-full" : "sm:justify-end"
                            )}>
                                {/* AI Action Group */}
                                {selectedNode.level === 1 && (
                                    <div className={cn(
                                        "flex items-center gap-2",
                                        isMobile ? "w-full grid grid-cols-3 pb-2 border-b border-border/40" : "mr-2 min-w-0 flex-wrap pr-2 border-r border-border/50"
                                    )}>
                                        <button
                                            onClick={() => handleDraft(true)}
                                            disabled={busy}
                                            className={cn(
                                                "h-9 flex items-center justify-center px-4 bg-purple-500/10 text-purple-500 border border-purple-500/20 rounded-xl hover:bg-purple-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0",
                                                isMobile && "min-w-0 px-1 h-auto min-h-11 text-xs"
                                            )}
                                            title="AI 深化卷剧情，并自动提取名词入知识库"
                                        >
                                            {isGeneratingAI ? (
                                                <Loader2 className="w-3.5 h-3.5 mr-2 animate-spin" />
                                            ) : (
                                                <Sparkles className="w-3.5 h-3.5 mr-2 group-hover:scale-110 transition-transform" />
                                            )}
                                            {isGeneratingAI ? '生成中' : '深化卷纲'}
                                        </button>
                                        <button
                                            onClick={() => handleBatch('summary')}
                                            disabled={busy}
                                            className={cn(
                                                "relative overflow-hidden h-9 flex items-center justify-center px-4 bg-indigo-500/10 text-indigo-500 border border-indigo-500/20 rounded-xl hover:bg-indigo-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0",
                                                isMobile && "min-w-0 px-1 h-auto min-h-11 text-xs"
                                            )}
                                            title="分批生成本卷下所有章节的简要大纲"
                                        >
                                            {isBatchGenerating && task.total > 0 && (
                                                <div
                                                    className="absolute left-0 top-0 bottom-0 bg-indigo-500/20 transition-all duration-300"
                                                    style={{ width: `${(task.current / task.total) * 100}%` }}
                                                />
                                            )}
                                            <div className="relative z-10 flex items-center">
                                                {isBatchGenerating ? <Loader2 className="w-3.5 h-3.5 mr-1 animate-spin" /> : <FileText className="w-3.5 h-3.5 mr-1" />}
                                                {isBatchGenerating ? `${task.current}/${task.total}` : '批量章纲'}
                                            </div>
                                        </button>
                                        <button
                                            onClick={() => handleBatch('title')}
                                            disabled={busy}
                                            className={cn(
                                                "relative overflow-hidden h-9 flex items-center justify-center px-4 bg-teal-500/10 text-teal-500 border border-teal-500/20 rounded-xl hover:bg-teal-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0",
                                                isMobile && "min-w-0 px-1 h-auto min-h-11 text-xs"
                                            )}
                                            title="根据章纲摘要批量生成富有悬念感的章节名"
                                        >
                                            {isBatchNaming && task.total > 0 && (
                                                <div
                                                    className="absolute left-0 top-0 bottom-0 bg-teal-500/20 transition-all duration-300"
                                                    style={{ width: `${(task.current / task.total) * 100}%` }}
                                                />
                                            )}
                                            <div className="relative z-10 flex items-center">
                                                {isBatchNaming ? (
                                                    <Loader2 className="w-3.5 h-3.5 mr-2 animate-spin" />
                                                ) : (
                                                    <FileText className="w-3.5 h-3.5 mr-2" />
                                                )}
                                                {isBatchNaming ? `${task.current}/${task.total}` : '批量命名'}
                                            </div>
                                        </button>
                                    </div>
                                )}

                                {selectedNode.level === 1 && (
                                    <label className="flex min-h-11 items-center gap-2 text-xs text-muted-foreground cursor-pointer mr-2 shrink-0">
                                        <input
                                            type="checkbox"
                                            disabled={busy}
                                            checked={skipExistingSummaries}
                                            onChange={e => setSkipExistingSummaries(e.target.checked)}
                                            className="rounded border-border text-primary focus:ring-primary/50 w-4 h-4"
                                        />
                                        跳过已有章纲
                                    </label>
                                )}
                                {/* Normal Action Group */}
                                {selectedNode.level === 2 && (
                                    <button
                                        disabled={busy}
                                        onClick={() => { setPendingChapterId(selectedNode.id); setActivePanel('write'); }}
                                        className={cn(
                                            "h-9 flex items-center justify-center px-4 bg-muted hover:bg-muted/80 text-foreground/80 border border-border/50 rounded-xl transition-all text-xs font-bold shrink-0",
                                            isMobile && "flex-1 min-w-[6rem] min-h-11 px-2 whitespace-nowrap"
                                        )}
                                    >
                                        <FileEdit className="w-3.5 h-3.5 mr-2" />
                                        <span className="hidden sm:inline">前往创作</span>正文
                                    </button>
                                )}
                                
                                {selectedNode.level < 3 && (
                                    <button
                                        onClick={handleAddChildNode}
                                        disabled={busy}
                                        className={cn(
                                            "h-9 flex items-center justify-center px-4 bg-muted hover:bg-muted/80 text-foreground/80 border border-border/50 rounded-xl transition-all text-xs font-bold shrink-0 disabled:opacity-50",
                                            isMobile && "flex-1 min-w-[6rem] min-h-11 px-2 whitespace-nowrap"
                                        )}
                                    >
                                        {saving ? <Loader2 className="w-3.5 h-3.5 mr-2 animate-spin" /> : <Plus className="w-3.5 h-3.5 mr-2" />}
                                        {saving ? '保存中...' : selectedNode.level === 1 ? '添加章节' : '添加小节'}
                                    </button>
                                )}

                                <button
                                    onClick={handleDeleteNode}
                                    disabled={busy}
                                    className={cn(
                                        "h-9 flex items-center justify-center px-4 text-red-500/70 hover:text-red-500 hover:bg-red-500/5 rounded-xl transition-all text-xs font-bold disabled:opacity-50",
                                        isMobile && "flex-1 min-w-[4rem] min-h-11 px-2"
                                    )}
                                >
                                    {saving ? '处理中...' : '删除'}
                                </button>

                                <button
                                    onClick={handleSaveNode}
                                    disabled={busy}
                                    className={cn(
                                        "h-9 flex items-center justify-center px-6 bg-primary text-primary-foreground rounded-xl hover:shadow-lg hover:shadow-primary/20 transition-all text-sm font-bold disabled:opacity-50 active:scale-95",
                                        isMobile && "flex-1 min-w-[6rem] min-h-11 px-2 whitespace-nowrap"
                                    )}
                                >
                                    {saving ? <Loader2 className="w-4 h-4 mr-2 animate-spin" /> : <Save className="w-4 h-4 mr-2" />}
                                    {saving ? '保存中...' : '保存'}
                                </button>
                            </div>
                        </div>

                        {volumeWorkflowState && (
                            <div className={cn(
                                "mb-5 rounded-xl border border-primary/15 bg-primary/5 text-xs leading-relaxed text-muted-foreground",
                                isMobile ? "p-3" : "p-4"
                            )}>
                                <div className="mb-2 flex flex-wrap items-center gap-2 text-foreground">
                                    <span className="font-bold">推荐流程</span>
                                    <span className="rounded-full bg-purple-500/10 px-2 py-0.5 text-purple-500">1 深化卷纲</span>
                                    <span className="rounded-full bg-indigo-500/10 px-2 py-0.5 text-indigo-500">2 生成章纲</span>
                                    <span className="rounded-full bg-teal-500/10 px-2 py-0.5 text-teal-500">3 生成章名</span>
                                </div>
                                <div className="space-y-1">
                                    <p>{volumeWorkflowState.nextStep}</p>
                                    <p>
                                        当前卷状态：卷纲{volumeWorkflowState.hasVolumeSummary ? '已填写' : '未深化'}；
                                        章纲 {volumeWorkflowState.chaptersWithSummaries}/{volumeWorkflowState.chapters.length}；
                                        章名 {volumeWorkflowState.chaptersWithCustomTitles}/{volumeWorkflowState.chapters.length}
                                    </p>
                                    {volumeWorkflowState.previousMissing.length > 0 && (
                                        <p className="text-amber-500">
                                            前序卷仍缺卷纲：{volumeWorkflowState.previousMissing.join('、')}。建议先补齐前序卷，当前卷生成时会按已有路线保守承接。
                                        </p>
                                    )}
                                </div>
                            </div>
                        )}

                        <div className={cn("space-y-6", isMobile && "space-y-5")}>
                            <div className="space-y-2">
                                <label className="text-sm font-semibold text-foreground/80 flex items-center">
                                    <FileEdit className="w-4 h-4 mr-2" />
                                    节点标题
                                </label>
                                <input
                                    type="text"
                                    readOnly={busy}
                                    value={editedTitle}
                                    onChange={e => setEditedTitle(e.target.value)}
                                    className="w-full bg-background border border-border/60 rounded-xl px-4 py-3 focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 transition-all font-medium text-lg"
                                />
                            </div>

                            <div className="space-y-2 flex-1 flex flex-col">
                                <label className="text-sm font-semibold text-foreground/80 flex items-center">
                                    <Settings2 className="w-4 h-4 mr-2" />
                                    剧情摘要与核心设定
                                </label>
                                <div className={cn("relative group flex-1", isMobile ? "min-h-[260px]" : "min-h-[300px]")}>
                                    <textarea
                                        readOnly={busy}
                                        value={editedSummary}
                                        onChange={e => setEditedSummary(e.target.value)}
                                        className={cn(
                                            "w-full h-full bg-background border border-border/60 rounded-xl p-4 focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 transition-all resize-none leading-relaxed",
                                            isMobile ? "min-h-[260px] pb-16 text-base" : "min-h-[300px] pb-16"
                                        )}
                                    />
                                    <button
                                        onClick={() => handleDraft(false)}
                                        disabled={busy}
                                        className={cn(
                                            "absolute bottom-4 right-4 bg-primary/10 backdrop-blur-sm text-primary p-2 rounded-lg transition-opacity hover:bg-primary/20 flex items-center disabled:opacity-100 disabled:cursor-not-allowed",
                                            isMobile ? "opacity-100 min-h-11" : "opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                                        )}
                                    >
                                        {isGeneratingAI ? <Loader2 className="w-4 h-4 mr-1 animate-spin" /> : <Sparkles className="w-4 h-4 mr-1" />}
                                        <span className="text-xs font-medium pr-1">{isGeneratingAI ? '生成中...' : 'AI 细节扩写'}</span>
                                    </button>
                                </div>
                            </div>

                            {selectedNode.level === 2 && (
                                <div className="space-y-2">
                                    <label className="text-sm font-semibold text-foreground/80 flex items-center">
                                        <Settings2 className="w-4 h-4 mr-2" />
                                        自定义写作要求
                                    </label>
                                    <textarea
                                        readOnly={busy}
                                        value={editedCustomReqs}
                                        onChange={e => setEditedCustomReqs(e.target.value)}
                                        className="w-full min-h-[120px] bg-background border border-border/60 rounded-xl p-4 focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 transition-all resize-none leading-relaxed"
                                        placeholder="如风格、节奏、禁忌、特殊剧情指令等，将以最高优先级注入 AI 写作提示词..."
                                    />
                                    <p className="text-xs text-muted-foreground">此内容将在 AI 创作时以最高优先级注入提示词，实现精细干预。</p>
                                </div>
                            )}
                        </div>
                    </div>
                ) : (
                    <div className="flex-1 flex flex-col items-center justify-center text-muted-foreground">
                        <FileText className="w-16 h-16 opacity-20 mb-4" />
                        <p>{outline.length > 0 ? '请在左侧选择一个节点进行编辑' : '大纲尚未初始化'}</p>
                    </div>
                )}
            </div>
            </div>
        </div>
    );
}
