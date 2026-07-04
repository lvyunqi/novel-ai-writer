import { useState, useEffect, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { Users, Map, Package, Clock, Plus, Search, X, Edit3, Trash2, Loader2, Globe, Link, Shield, Zap, Sparkles, RefreshCw, GitBranch, Timer } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useAppStore } from '../store';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';
import { isMobilePlatform } from '../lib/platform';
import { cn } from '../lib/utils';
import { appAlert, appConfirm } from '../components/ui/AppDialog';

// 与 Rust KnowledgeEntryData 对齐的类型
interface KnowledgeEntry {
    id: string;
    category: string;
    name: string;
    description: string;
    attributes: Record<string, unknown>;
    source_refs?: unknown[];
    confidence?: number;
    status?: 'confirmed' | 'candidate' | 'conflicted' | string;
    first_appearance: string;
    last_updated: string;
    related_entries: string[];
}

const categories = [
    { id: 'character', label: '角色设定', icon: Users, color: 'text-blue-400' },
    { id: 'relationship', label: '人物关系', icon: Link, color: 'text-pink-400' },
    { id: 'faction', label: '势力组织', icon: Shield, color: 'text-indigo-400' },
    { id: 'system_rule', label: '体系与功法', icon: Zap, color: 'text-yellow-400' },
    { id: 'location', label: '地理事物', icon: Map, color: 'text-emerald-400' },
    { id: 'item', label: '道具与宝物', icon: Package, color: 'text-purple-400' },
    { id: 'event', label: '历史大事件', icon: Clock, color: 'text-orange-400' },
    { id: 'world', label: '世界观设定', icon: Globe, color: 'text-rose-400' },
    { id: 'plot_thread', label: '伏笔线索', icon: GitBranch, color: 'text-cyan-400' },
    { id: 'timeline', label: '时间线', icon: Timer, color: 'text-teal-400' },
];

// 类别标签中文映射
const categoryLabelMap: Record<string, string> = {};
categories.forEach(c => { categoryLabelMap[c.id] = c.label; });

const knowledgeStatusLabel: Record<string, string> = {
    confirmed: '已确认',
    candidate: '候选',
    conflicted: '冲突',
};

// ======================== 结构化表单类型 ========================

interface CharacterForm {
    name: string;
    description: string;
    aliases: string;
    role: string;
    gender: string;
    age: string;
    // 外貌
    app_height: string;
    app_build: string;
    app_face: string;
    app_hair: string;
    app_marks: string;
    app_attire: string;
    // 性格
    core_traits: string;
    flaws: string;
    fears: string;
    desires: string;
    // 说话风格
    speech_style: string;
    catchphrases: string;
    speech_habits: string;
    // 人物弧光
    arc_starting: string;
    arc_type: string;
    arc_turning: string;
    arc_ending: string;
    // 能力
    power_system: string;
    signature_moves: string;
    limitations: string;
    // 背景
    backstory: string;
}

const emptyCharacterForm: CharacterForm = {
    name: '', description: '', aliases: '', role: 'supporting', gender: '', age: '',
    app_height: '', app_build: '', app_face: '', app_hair: '', app_marks: '', app_attire: '',
    core_traits: '', flaws: '', fears: '', desires: '',
    speech_style: '', catchphrases: '', speech_habits: '',
    arc_starting: '', arc_type: '成长型', arc_turning: '', arc_ending: '',
    power_system: '', signature_moves: '', limitations: '',
    backstory: '',
};

interface RelationshipForm {
    name: string;
    description: string;
    source_character: string;
    target_character: string;
    relationship_type: string;
    dynamics: string;
    tension_points: string;
}

const emptyRelationshipForm: RelationshipForm = {
    name: '', description: '', source_character: '', target_character: '',
    relationship_type: 'friend', dynamics: '', tension_points: '',
};

interface PlotThreadForm {
    name: string;
    description: string;
    thread_type: string;
    priority: string;
    status: string;
    planted_at: string;
    expected_resolution: string;
    connected_characters: string;
    connected_threads: string;
}

const emptyPlotThreadForm: PlotThreadForm = {
    name: '', description: '', thread_type: 'mystery', priority: 'secondary',
    status: 'planted', planted_at: '', expected_resolution: '',
    connected_characters: '', connected_threads: '',
};

interface TimelineForm {
    name: string;
    description: string;
    timeline_type: string;
}

const emptyTimelineForm: TimelineForm = {
    name: '', description: '', timeline_type: 'main',
};

// 通用表单
const emptyGenericForm = { name: '', description: '', category: 'character', attributes: '{}' };

// ======================== 辅助函数 ========================

function splitLines(s: string): string[] {
    return s.split(/[,，\n]/).map(x => x.trim()).filter(Boolean);
}

function joinTextList(value: unknown): string {
    if (Array.isArray(value)) return value.map(String).join('，');
    if (typeof value === 'string') return value;
    return '';
}

function characterFormToAttributes(f: CharacterForm): Record<string, unknown> {
    return {
        aliases: splitLines(f.aliases),
        role: f.role,
        gender: f.gender,
        age: f.age,
        appearance: {
            height: f.app_height, build: f.app_build, face: f.app_face,
            hair: f.app_hair, distinguishing_marks: f.app_marks, usual_attire: f.app_attire,
        },
        personality: {
            core_traits: splitLines(f.core_traits),
            flaws: splitLines(f.flaws),
            fears: splitLines(f.fears),
            desires: splitLines(f.desires),
        },
        speech: {
            style: f.speech_style,
            catchphrases: splitLines(f.catchphrases),
            habits: f.speech_habits,
        },
        character_arc: {
            starting_state: f.arc_starting,
            arc_type: f.arc_type,
            turning_points: splitLines(f.arc_turning),
            ending_state: f.arc_ending,
        },
        abilities: {
            power_system: f.power_system,
            signature_moves: splitLines(f.signature_moves),
            limitations: f.limitations,
        },
        backstory: f.backstory,
    };
}

function attributesToCharacterForm(attrs: Record<string, unknown>, name: string, desc: string): CharacterForm {
    const a = attrs as any;
    const ap = a.appearance || {};
    const pe = a.personality || {};
    const sp = a.speech || {};
    const ca = a.character_arc || {};
    const ab = a.abilities || {};
    return {
        name, description: desc,
        aliases: joinTextList(a.aliases || a.alias || a.nicknames),
        role: a.role || 'supporting',
        gender: a.gender || '',
        age: a.age || '',
        app_height: ap.height || '', app_build: ap.build || '', app_face: ap.face || '',
        app_hair: ap.hair || '', app_marks: ap.distinguishing_marks || '', app_attire: ap.usual_attire || '',
        core_traits: (pe.core_traits || []).join('，'),
        flaws: (pe.flaws || []).join('，'),
        fears: (pe.fears || []).join('，'),
        desires: (pe.desires || []).join('，'),
        speech_style: sp.style || '',
        catchphrases: (sp.catchphrases || []).join('，'),
        speech_habits: sp.habits || '',
        arc_starting: ca.starting_state || '',
        arc_type: ca.arc_type || '成长型',
        arc_turning: (ca.turning_points || []).join('\n'),
        arc_ending: ca.ending_state || '',
        power_system: ab.power_system || '',
        signature_moves: (ab.signature_moves || []).join('，'),
        limitations: ab.limitations || '',
        backstory: a.backstory || '',
    };
}

function relationshipFormToAttributes(f: RelationshipForm): Record<string, unknown> {
    return {
        source_character: f.source_character,
        target_character: f.target_character,
        relationship_type: f.relationship_type,
        bidirectional: true,
        dynamics: f.dynamics,
        tension_points: splitLines(f.tension_points),
    };
}

function attributesToRelationshipForm(attrs: Record<string, unknown>, name: string, desc: string): RelationshipForm {
    const a = attrs as any;
    return {
        name, description: desc,
        source_character: a.source_character || '',
        target_character: a.target_character || '',
        relationship_type: a.relationship_type || 'friend',
        dynamics: a.dynamics || '',
        tension_points: (a.tension_points || []).join('，'),
    };
}

function plotThreadFormToAttributes(f: PlotThreadForm): Record<string, unknown> {
    return {
        thread_type: f.thread_type,
        priority: f.priority,
        status: f.status,
        planted_at: f.planted_at,
        expected_resolution: f.expected_resolution,
        connected_characters: splitLines(f.connected_characters),
        connected_threads: splitLines(f.connected_threads),
    };
}

function attributesToPlotThreadForm(attrs: Record<string, unknown>, name: string, desc: string): PlotThreadForm {
    const a = attrs as any;
    return {
        name, description: desc,
        thread_type: a.thread_type || 'mystery',
        priority: a.priority || 'secondary',
        status: a.status || 'planted',
        planted_at: a.planted_at || '',
        expected_resolution: a.expected_resolution || '',
        connected_characters: (a.connected_characters || []).join('，'),
        connected_threads: (a.connected_threads || []).join('，'),
    };
}

// ======================== 小组件 ========================

function FormField({ label, children, hint }: { label: string; children: React.ReactNode; hint?: string }) {
    return (
        <div>
            <label className="block text-xs font-medium mb-1 text-foreground/80">{label}</label>
            {children}
            {hint && <p className="text-[10px] text-muted-foreground mt-0.5">{hint}</p>}
        </div>
    );
}

function FormInput({ value, onChange, placeholder, className }: { value: string; onChange: (v: string) => void; placeholder?: string; className?: string }) {
    return (
        <input
            type="text"
            value={value}
            onChange={e => onChange(e.target.value)}
            placeholder={placeholder}
            className={`w-full bg-background border border-border rounded-lg px-3 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 ${className || ''}`}
        />
    );
}

function FormTextarea({ value, onChange, placeholder, rows }: { value: string; onChange: (v: string) => void; placeholder?: string; rows?: number }) {
    return (
        <textarea
            value={value}
            onChange={e => onChange(e.target.value)}
            placeholder={placeholder}
            rows={rows || 2}
            className="w-full bg-background border border-border rounded-lg px-3 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
        />
    );
}

function FormSelect({ value, onChange, options }: { value: string; onChange: (v: string) => void; options: { value: string; label: string }[] }) {
    return (
        <select
            value={value}
            onChange={e => onChange(e.target.value)}
            className="w-full bg-background border border-border rounded-lg px-3 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        >
            {options.map(o => <option key={o.value} value={o.value}>{o.label}</option>)}
        </select>
    );
}

function SectionHeader({ title }: { title: string }) {
    return <h4 className="text-sm font-bold text-foreground/90 border-b border-border/30 pb-1 mb-2 mt-3">{title}</h4>;
}

// ======================== 主组件 ========================

export function KnowledgeBase() {
    const { projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmMaxTokens } = useAppStore();
    const isMobile = isMobilePlatform();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const [activeTab, setActiveTab] = useState('character');
    const [searchQuery, setSearchQuery] = useState('');
    const [entries, setEntries] = useState<KnowledgeEntry[]>([]);
    const [loading, setLoading] = useState(false);

    // 所有人物列表（用于关系编辑中选择人物）
    const [allCharacters, setAllCharacters] = useState<string[]>([]);

    // Modal 状态
    const [showModal, setShowModal] = useState(false);
    const [editingEntry, setEditingEntry] = useState<KnowledgeEntry | null>(null);
    const [saving, setSaving] = useState(false);

    // 各类别表单状态
    const [charForm, setCharForm] = useState<CharacterForm>(emptyCharacterForm);
    const [relForm, setRelForm] = useState<RelationshipForm>(emptyRelationshipForm);
    const [plotForm, setPlotForm] = useState<PlotThreadForm>(emptyPlotThreadForm);
    const [timelineForm, setTimelineForm] = useState<TimelineForm>(emptyTimelineForm);
    const [genericForm, setGenericForm] = useState(emptyGenericForm);
    const [modalCategory, setModalCategory] = useState('character');

    // AI 精炼状态
    const [showRefineModal, setShowRefineModal] = useState(false);
    const [refineVolumes, setRefineVolumes] = useState<{ id: string, title: string }[]>([]);
    const [selectedVolIds, setSelectedVolIds] = useState<string[]>([]);
    const [isRefining, setIsRefining] = useState(false);
    const [refineProgress, setRefineProgress] = useState<string>('');

    // 去重状态
    const [isDeduplicating, setIsDeduplicating] = useState(false);

    // 加载所有人物名（用于关系编辑器）
    useEffect(() => {
        if (!projectPath) return;
        invoke<KnowledgeEntry[]>('list_knowledge_entries', { projectPath, category: 'character' })
            .then(res => setAllCharacters(res.map(e => e.name)))
            .catch(() => {});
    }, [projectPath, entries]);

    // 加载数据 - 搜索时全局搜索（不限当前 tab），空搜索时按 tab 分类加载
    const loadEntries = useCallback(async () => {
        if (!projectPath) return;
        setLoading(true);
        try {
            if (searchQuery.trim()) {
                // 全局搜索：不传 category，搜索所有分类
                const results = await invoke<KnowledgeEntry[]>('search_knowledge', {
                    projectPath,
                    query: searchQuery,
                    category: null,
                });
                setEntries(results);
            } else {
                const results = await invoke<KnowledgeEntry[]>('list_knowledge_entries', {
                    projectPath,
                    category: activeTab,
                });
                setEntries(results);
            }
        } catch (err) {
            console.error('加载知识库失败:', err);
        } finally {
            setLoading(false);
        }
    }, [projectPath, activeTab, searchQuery]);

    useEffect(() => {
        loadEntries();
    }, [loadEntries]);

    // 打开新增 Modal
    const openAddModal = () => {
        setEditingEntry(null);
        setModalCategory(activeTab);
        setCharForm(emptyCharacterForm);
        setRelForm(emptyRelationshipForm);
        setPlotForm(emptyPlotThreadForm);
        setTimelineForm(emptyTimelineForm);
        setGenericForm({ ...emptyGenericForm, category: activeTab });
        setShowModal(true);
    };

    // 打开编辑 Modal
    const openEditModal = (entry: KnowledgeEntry) => {
        setEditingEntry(entry);
        setModalCategory(entry.category);

        if (entry.category === 'character') {
            setCharForm(attributesToCharacterForm(entry.attributes, entry.name, entry.description));
        } else if (entry.category === 'relationship') {
            setRelForm(attributesToRelationshipForm(entry.attributes, entry.name, entry.description));
        } else if (entry.category === 'plot_thread') {
            setPlotForm(attributesToPlotThreadForm(entry.attributes, entry.name, entry.description));
        } else if (entry.category === 'timeline') {
            setTimelineForm({ name: entry.name, description: entry.description, timeline_type: (entry.attributes as any).timeline_type || 'main' });
        } else {
            setGenericForm({
                name: entry.name,
                description: entry.description,
                category: entry.category,
                attributes: JSON.stringify(entry.attributes, null, 2),
            });
        }
        setShowModal(true);
    };

    // 构建提交数据
    const buildSubmitData = (): { name: string; description: string; category: string; attributes: Record<string, unknown> } => {
        switch (modalCategory) {
            case 'character':
                return {
                    name: charForm.name, description: charForm.description,
                    category: 'character', attributes: characterFormToAttributes(charForm),
                };
            case 'relationship': {
                const name = relForm.name || `${relForm.source_character} × ${relForm.target_character}`;
                return {
                    name, description: relForm.description,
                    category: 'relationship', attributes: relationshipFormToAttributes(relForm),
                };
            }
            case 'plot_thread':
                return {
                    name: plotForm.name, description: plotForm.description,
                    category: 'plot_thread', attributes: plotThreadFormToAttributes(plotForm),
                };
            case 'timeline':
                return {
                    name: timelineForm.name, description: timelineForm.description,
                    category: 'timeline', attributes: { timeline_type: timelineForm.timeline_type, events: [] },
                };
            default: {
                let parsedAttrs: Record<string, unknown> = {};
                try { parsedAttrs = JSON.parse(genericForm.attributes); } catch { /* ignore */ }
                return {
                    name: genericForm.name, description: genericForm.description,
                    category: modalCategory, attributes: parsedAttrs,
                };
            }
        }
    };

    // 提交表单
    const handleSubmit = async () => {
        if (!projectPath) return;
        const data = buildSubmitData();
        if (!data.name.trim()) return;

        setSaving(true);
        try {
            if (editingEntry) {
                await invoke('update_knowledge_entry', {
                    projectPath,
                    entryId: editingEntry.id,
                    name: data.name,
                    description: data.description,
                    category: data.category,
                    attributes: data.attributes,
                });
            } else {
                await invoke('add_knowledge_entry', {
                    projectPath,
                    category: data.category,
                    name: data.name,
                    description: data.description,
                    attributes: data.attributes,
                });
            }
            setShowModal(false);
            await loadEntries();
        } catch (err) {
            console.error('保存失败:', err);
        } finally {
            setSaving(false);
        }
    };

    // 删除条目（带二次确认）
    const handleDelete = async (entryId: string, entryName?: string) => {
        if (!projectPath) return;
        const confirmed = await appConfirm({
            title: '删除知识条目',
            message: `确定要删除「${entryName || '该条目'}」吗？此操作不可撤回。`,
            variant: 'warning',
            confirmText: '删除',
            cancelText: '取消',
        });
        if (!confirmed) return;
        try {
            await invoke('delete_knowledge_entry', { projectPath, entryId });
            await loadEntries();
        } catch (err) {
            console.error('删除失败:', err);
        }
    };

    // 唤起精炼 Modal
    const openRefineModal = async () => {
        if (!projectPath) {
            await appAlert({ title: '缺少项目', message: '请先选择一个项目路径。', variant: 'warning' });
            return;
        }
        try {
            const res = await invoke<any>('load_outline', { projectPath });
            if (res.success && res.data) {
                try {
                    const parsedData = JSON.parse(res.data);
                    const volumesData = parsedData.volumes || [];
                    const vols = volumesData.map((v: any) => ({ id: v.id, title: v.title }));
                    setRefineVolumes(vols);
                    setSelectedVolIds(vols.map((v: any) => v.id));
                    setShowRefineModal(true);
                } catch (parseErr) {
                    console.error('解析大纲数据失败:', parseErr);
                    await appAlert({ title: '解析失败', message: "解析大纲数据失败：" + String(parseErr), variant: 'error' });
                }
            } else {
                await appAlert({ title: '获取大纲失败', message: "获取大纲失败或数据为空：" + (res.error || "未知错误"), variant: 'error' });
            }
        } catch (e) {
            await appAlert({ title: '获取大纲失败', message: "获取大纲接口调用失败：" + String(e), variant: 'error' });
        }
    };

    // 执行 AI 精炼
    const handleRefine = async () => {
        if (!projectPath || selectedVolIds.length === 0) {
            await appAlert({ title: '请选择卷', message: '请至少选择一卷。', variant: 'warning' });
            return;
        }
        if (!llmApiKey) {
            await appAlert({ title: '缺少模型配置', message: '请先在设置页配置大模型 API Key。', variant: 'warning' });
            return;
        }

        setIsRefining(true);
        setRefineProgress('准备分析...');

        let unlisten: () => void;
        try {
            unlisten = await listen<string>('kb-refine-progress', (event) => {
                setRefineProgress(event.payload);
            });

            const res = await invoke<any>('refine_knowledge_from_outline', {
                projectPath,
                volumeIds: selectedVolIds,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey || '',
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
            });

            if (res.success) {
                await appAlert({ title: '精炼完成', message: res.data || '知识库精炼完成。', variant: 'success' });
                await loadEntries();
                setShowRefineModal(false);
            } else {
                await appAlert({ title: '精炼失败', message: '精炼失败：' + res.error, variant: 'error' });
            }
        } catch (e) {
            await appAlert({ title: '请求出错', message: '请求出错：' + e, variant: 'error' });
        } finally {
            setIsRefining(false);
            if (unlisten!) unlisten();
            setRefineProgress('');
        }
    };

    // 清理重复条目
    const handleDeduplicate = async () => {
        if (!projectPath) return;
        const confirmed = await appConfirm({
            title: '清理重复条目',
            message: '确认要清理知识库中的重复条目吗？同名同类别的条目将被合并，并保留属性最完整的版本。',
            variant: 'warning',
            confirmText: '开始清理',
            cancelText: '取消',
        });
        if (!confirmed) return;
        setIsDeduplicating(true);
        try {
            const res = await invoke<{ success: boolean; data?: string; error?: string }>('deduplicate_knowledge', { projectPath });
            if (res.success) {
                await appAlert({ title: '清理完成', message: res.data || '重复条目已清理。', variant: 'success' });
                await loadEntries();
            } else {
                await appAlert({ title: '清理失败', message: '清理失败：' + res.error, variant: 'error' });
            }
        } catch (e) {
            await appAlert({ title: '请求出错', message: '请求出错：' + e, variant: 'error' });
        } finally {
            setIsDeduplicating(false);
        }
    };

    // 获取卡片额外信息
    const getCardMeta = (item: KnowledgeEntry): string => {
        const a = item.attributes as any;
        if (item.category === 'character') {
            const parts = [];
            if (a.role) {
                const roleMap: Record<string, string> = { protagonist: '主角', antagonist: '反派', supporting: '配角', minor: '路人', '主角': '主角', '反派': '反派', '配角': '配角', '路人': '路人', '重要配角': '重要配角', '女主角之一': '女主角' };
                parts.push(roleMap[a.role] || a.role);
            }
            if (a.gender) parts.push(a.gender);
            if (Array.isArray(a.aliases) && a.aliases.length > 0) {
                parts.push(`别名 ${a.aliases.slice(0, 3).join(' / ')}`);
            }
            // 弧光类型
            const arc = a.character_arc || {};
            if (arc.arc_type) parts.push(arc.arc_type);
            return parts.join(' · ');
        }
        if (item.category === 'relationship') {
            const typeMap: Record<string, string> = { family: '亲属', mentor: '师徒', friend: '友人', rival: '对手', romantic: '恋人', enemy: '敌人', alliance: '同盟' };
            return `${a.source_character || '?'} ↔ ${a.target_character || '?'} · ${typeMap[a.relationship_type] || a.relationship_type || ''}`;
        }
        if (item.category === 'plot_thread') {
            const statusMap: Record<string, string> = { planted: '已埋设', hinted: '已暗示', active: '进行中', partially_resolved: '部分揭示', resolved: '已回收', abandoned: '已废弃' };
            const priMap: Record<string, string> = { main: '主线', secondary: '支线', minor: '细线' };
            const clues = a.clues || [];
            const clueInfo = clues.length > 0 ? ` · ${clues.length}条线索` : '';
            return `${priMap[a.priority] || ''} · ${statusMap[a.status] || a.status || ''}${clueInfo}`;
        }
        if (item.category === 'timeline') {
            const evts = a.events || [];
            return `${evts.length} 个事件`;
        }
        return '';
    };

    // 未加载项目时展示提示
    if (!projectPath) {
        return (
            <div className="flex flex-col items-center justify-center h-full text-muted-foreground">
                <Package className="w-16 h-16 mb-4 opacity-30" />
                <p className="text-lg">请先加载一个小说项目</p>
                <p className="text-sm mt-2 opacity-60">在「项目管理」页面中输入项目路径</p>
            </div>
        );
    }

    // ======================== 渲染结构化表单 ========================

    const renderCharacterFormFields = () => (
        <div className={cn("space-y-3 overflow-y-auto pr-1 custom-scrollbar", isMobile ? "max-h-[68vh]" : "max-h-[60vh]")}>
            <SectionHeader title="基本信息" />
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="名称">
                    <FormInput value={charForm.name} onChange={v => setCharForm(f => ({ ...f, name: v }))} placeholder="角色名" />
                </FormField>
                <FormField label="角色定位">
                    <FormSelect value={charForm.role} onChange={v => setCharForm(f => ({ ...f, role: v }))} options={[
                        { value: 'protagonist', label: '主角' }, { value: 'antagonist', label: '反派' },
                        { value: 'supporting', label: '配角' }, { value: 'minor', label: '路人' },
                    ]} />
                </FormField>
                <FormField label="性别"><FormInput value={charForm.gender} onChange={v => setCharForm(f => ({ ...f, gender: v }))} placeholder="男/女/其他" /></FormField>
                <FormField label="年龄"><FormInput value={charForm.age} onChange={v => setCharForm(f => ({ ...f, age: v }))} placeholder="18" /></FormField>
            </div>
            <FormField label="简要描述"><FormTextarea value={charForm.description} onChange={v => setCharForm(f => ({ ...f, description: v }))} placeholder="一句话描述角色..." /></FormField>
            <FormField label="别名/称呼" hint="逗号或换行分隔">
                <FormInput value={charForm.aliases} onChange={v => setCharForm(f => ({ ...f, aliases: v }))} placeholder="小林，守闸人" />
            </FormField>

            <SectionHeader title="外貌特征" />
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="身高体型"><FormInput value={charForm.app_height} onChange={v => setCharForm(f => ({ ...f, app_height: v }))} placeholder="修长" /></FormField>
                <FormField label="体格"><FormInput value={charForm.app_build} onChange={v => setCharForm(f => ({ ...f, app_build: v }))} placeholder="偏瘦但筋骨分明" /></FormField>
                <FormField label="面容"><FormInput value={charForm.app_face} onChange={v => setCharForm(f => ({ ...f, app_face: v }))} placeholder="剑眉星目" /></FormField>
                <FormField label="发型"><FormInput value={charForm.app_hair} onChange={v => setCharForm(f => ({ ...f, app_hair: v }))} placeholder="黑发束冠" /></FormField>
            </div>
            <FormField label="辨识特征"><FormInput value={charForm.app_marks} onChange={v => setCharForm(f => ({ ...f, app_marks: v }))} placeholder="左肩有一道旧伤疤" /></FormField>
            <FormField label="常见着装"><FormInput value={charForm.app_attire} onChange={v => setCharForm(f => ({ ...f, app_attire: v }))} placeholder="青色长袍，腰悬长剑" /></FormField>

            <SectionHeader title="性格特征" />
            <FormField label="核心性格" hint="逗号分隔"><FormInput value={charForm.core_traits} onChange={v => setCharForm(f => ({ ...f, core_traits: v }))} placeholder="坚毅，重情义，偏执" /></FormField>
            <FormField label="性格缺陷" hint="逗号分隔"><FormInput value={charForm.flaws} onChange={v => setCharForm(f => ({ ...f, flaws: v }))} placeholder="过于执着，不善表达" /></FormField>
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="恐惧"><FormInput value={charForm.fears} onChange={v => setCharForm(f => ({ ...f, fears: v }))} placeholder="失去重要的人" /></FormField>
                <FormField label="渴望"><FormInput value={charForm.desires} onChange={v => setCharForm(f => ({ ...f, desires: v }))} placeholder="为师门报仇" /></FormField>
            </div>

            <SectionHeader title="说话风格" />
            <FormField label="语言风格"><FormInput value={charForm.speech_style} onChange={v => setCharForm(f => ({ ...f, speech_style: v }))} placeholder="言简意赅，偶尔冷幽默" /></FormField>
            <FormField label="口头禅" hint="逗号分隔"><FormInput value={charForm.catchphrases} onChange={v => setCharForm(f => ({ ...f, catchphrases: v }))} placeholder="剑在人在，无需多言" /></FormField>
            <FormField label="说话习惯"><FormInput value={charForm.speech_habits} onChange={v => setCharForm(f => ({ ...f, speech_habits: v }))} placeholder="思考时会摸剑柄" /></FormField>

            <SectionHeader title="人物弧光" />
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="起始状态"><FormInput value={charForm.arc_starting} onChange={v => setCharForm(f => ({ ...f, arc_starting: v }))} placeholder="满怀仇恨的少年" /></FormField>
                <FormField label="弧光类型">
                    <FormSelect value={charForm.arc_type} onChange={v => setCharForm(f => ({ ...f, arc_type: v }))} options={[
                        { value: '成长型', label: '成长型' }, { value: '堕落型', label: '堕落型' },
                        { value: '救赎型', label: '救赎型' }, { value: '觉醒型', label: '觉醒型' }, { value: '悲剧型', label: '悲剧型' },
                    ]} />
                </FormField>
            </div>
            <FormField label="关键转折点" hint="每行一个"><FormTextarea value={charForm.arc_turning} onChange={v => setCharForm(f => ({ ...f, arc_turning: v }))} placeholder="发现师门灭门真相比想象复杂&#10;被敌人所救产生动摇" rows={3} /></FormField>
            <FormField label="终局状态"><FormInput value={charForm.arc_ending} onChange={v => setCharForm(f => ({ ...f, arc_ending: v }))} placeholder="放下执念的青年宗师" /></FormField>

            <SectionHeader title="能力设定" />
            <FormField label="力量体系" hint="稳定设定，临时境界/实力请在角色状态里维护"><FormInput value={charForm.power_system} onChange={v => setCharForm(f => ({ ...f, power_system: v }))} placeholder="剑道修炼" /></FormField>
            <FormField label="招牌技能" hint="逗号分隔"><FormInput value={charForm.signature_moves} onChange={v => setCharForm(f => ({ ...f, signature_moves: v }))} placeholder="青云剑诀，落雁十三式" /></FormField>
            <FormField label="能力限制"><FormInput value={charForm.limitations} onChange={v => setCharForm(f => ({ ...f, limitations: v }))} placeholder="体内有暗伤" /></FormField>

            <SectionHeader title="背景故事" />
            <FormField label="角色背景"><FormTextarea value={charForm.backstory} onChange={v => setCharForm(f => ({ ...f, backstory: v }))} placeholder="青云门弟子，三年前师门被灭..." rows={4} /></FormField>
        </div>
    );

    const renderRelationshipFormFields = () => (
        <div className="space-y-3">
            <FormField label="关系名称" hint="如不填则自动生成">
                <FormInput value={relForm.name} onChange={v => setRelForm(f => ({ ...f, name: v }))} placeholder="李青云 × 苏雪晴" />
            </FormField>
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="角色A">
                    {allCharacters.length > 0 ? (
                        <select value={relForm.source_character} onChange={e => setRelForm(f => ({ ...f, source_character: e.target.value }))}
                            className="w-full bg-background border border-border rounded-lg px-3 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50">
                            <option value="">选择角色...</option>
                            {allCharacters.map(n => <option key={n} value={n}>{n}</option>)}
                        </select>
                    ) : (
                        <FormInput value={relForm.source_character} onChange={v => setRelForm(f => ({ ...f, source_character: v }))} placeholder="角色名" />
                    )}
                </FormField>
                <FormField label="角色B">
                    {allCharacters.length > 0 ? (
                        <select value={relForm.target_character} onChange={e => setRelForm(f => ({ ...f, target_character: e.target.value }))}
                            className="w-full bg-background border border-border rounded-lg px-3 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50">
                            <option value="">选择角色...</option>
                            {allCharacters.map(n => <option key={n} value={n}>{n}</option>)}
                        </select>
                    ) : (
                        <FormInput value={relForm.target_character} onChange={v => setRelForm(f => ({ ...f, target_character: v }))} placeholder="角色名" />
                    )}
                </FormField>
            </div>
            <FormField label="关系类型">
                <FormSelect value={relForm.relationship_type} onChange={v => setRelForm(f => ({ ...f, relationship_type: v }))} options={[
                    { value: 'family', label: '亲属' }, { value: 'mentor', label: '师徒' },
                    { value: 'friend', label: '友人' }, { value: 'rival', label: '对手' },
                    { value: 'romantic', label: '恋人' }, { value: 'enemy', label: '敌人' },
                    { value: 'alliance', label: '同盟' },
                ]} />
            </FormField>
            <FormField label="描述"><FormTextarea value={relForm.description} onChange={v => setRelForm(f => ({ ...f, description: v }))} placeholder="从对手到知己再到恋人的关系演变" /></FormField>
            <FormField label="关系动态"><FormTextarea value={relForm.dynamics} onChange={v => setRelForm(f => ({ ...f, dynamics: v }))} placeholder="初期互相看不惯，在共同历险中建立信任" /></FormField>
            <FormField label="紧张点/冲突源" hint="逗号分隔"><FormInput value={relForm.tension_points} onChange={v => setRelForm(f => ({ ...f, tension_points: v }))} placeholder="身份秘密，门派立场对立" /></FormField>
        </div>
    );

    const renderPlotThreadFormFields = () => (
        <div className="space-y-3">
            <FormField label="伏笔名称"><FormInput value={plotForm.name} onChange={v => setPlotForm(f => ({ ...f, name: v }))} placeholder="师门灭亡真相" /></FormField>
            <FormField label="描述"><FormTextarea value={plotForm.description} onChange={v => setPlotForm(f => ({ ...f, description: v }))} placeholder="贯穿全书的核心悬念线" /></FormField>
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-3")}>
                <FormField label="类型">
                    <FormSelect value={plotForm.thread_type} onChange={v => setPlotForm(f => ({ ...f, thread_type: v }))} options={[
                        { value: 'mystery', label: '悬疑' }, { value: 'romance', label: '感情' },
                        { value: 'power', label: '力量' }, { value: 'revenge', label: '复仇' },
                        { value: 'prophecy', label: '预言' }, { value: 'secret', label: '秘密' },
                    ]} />
                </FormField>
                <FormField label="优先级">
                    <FormSelect value={plotForm.priority} onChange={v => setPlotForm(f => ({ ...f, priority: v }))} options={[
                        { value: 'main', label: '主线' }, { value: 'secondary', label: '支线' }, { value: 'minor', label: '细线' },
                    ]} />
                </FormField>
                <FormField label="状态">
                    <FormSelect value={plotForm.status} onChange={v => setPlotForm(f => ({ ...f, status: v }))} options={[
                        { value: 'planted', label: '已埋设' }, { value: 'hinted', label: '已暗示' }, { value: 'active', label: '进行中' },
                        { value: 'partially_resolved', label: '部分揭示' }, { value: 'resolved', label: '已回收' },
                        { value: 'abandoned', label: '已废弃' },
                    ]} />
                </FormField>
            </div>
            <div className={cn("grid gap-3", isMobile ? "grid-cols-1" : "grid-cols-2")}>
                <FormField label="埋设位置"><FormInput value={plotForm.planted_at} onChange={v => setPlotForm(f => ({ ...f, planted_at: v }))} placeholder="第一卷第1章" /></FormField>
                <FormField label="预期揭示"><FormInput value={plotForm.expected_resolution} onChange={v => setPlotForm(f => ({ ...f, expected_resolution: v }))} placeholder="第三卷" /></FormField>
            </div>
            <FormField label="关联角色" hint="逗号分隔"><FormInput value={plotForm.connected_characters} onChange={v => setPlotForm(f => ({ ...f, connected_characters: v }))} placeholder="李青云，黑衣人" /></FormField>
            <FormField label="关联伏笔" hint="逗号分隔"><FormInput value={plotForm.connected_threads} onChange={v => setPlotForm(f => ({ ...f, connected_threads: v }))} placeholder="朝廷阴谋线" /></FormField>

            {/* 显示已有线索 */}
            {editingEntry && (editingEntry.attributes as any).clues && (
                <>
                    <SectionHeader title="已记录线索" />
                    <div className="space-y-2 max-h-40 overflow-y-auto custom-scrollbar">
                        {((editingEntry.attributes as any).clues || []).map((clue: any, idx: number) => (
                            <div key={idx} className="p-2 bg-muted/30 rounded-lg text-xs border border-border/30">
                                <div className="flex justify-between">
                                    <span className="font-medium text-primary">{clue.chapter}</span>
                                    <span className={`px-1.5 py-0.5 rounded text-[10px] ${
                                        clue.type === 'plant' ? 'bg-green-500/10 text-green-500' :
                                        clue.type === 'hint' ? 'bg-amber-500/10 text-amber-500' :
                                        clue.type === 'reveal' ? 'bg-blue-500/10 text-blue-500' :
                                        clue.type === 'resolve' ? 'bg-purple-500/10 text-purple-500' :
                                        'bg-red-500/10 text-red-500'
                                    }`}>
                                        {clue.type === 'plant' ? '埋设' : clue.type === 'hint' ? '暗示' : clue.type === 'reveal' ? '揭露' : clue.type === 'resolve' ? '解决' : clue.type}
                                    </span>
                                </div>
                                <p className="mt-1 text-muted-foreground">{clue.content}</p>
                            </div>
                        ))}
                    </div>
                </>
            )}
        </div>
    );

    const renderTimelineFormFields = () => (
        <div className="space-y-3">
            <FormField label="时间线名称"><FormInput value={timelineForm.name} onChange={v => setTimelineForm(f => ({ ...f, name: v }))} placeholder="主线时间轴" /></FormField>
            <FormField label="描述"><FormTextarea value={timelineForm.description} onChange={v => setTimelineForm(f => ({ ...f, description: v }))} placeholder="故事主线的时间推进记录" /></FormField>
            <FormField label="时间线类型">
                <FormSelect value={timelineForm.timeline_type} onChange={v => setTimelineForm(f => ({ ...f, timeline_type: v }))} options={[
                    { value: 'main', label: '主线' }, { value: 'backstory', label: '前史' }, { value: 'parallel', label: '平行线' },
                ]} />
            </FormField>

            {/* 显示已有事件 */}
            {editingEntry && (editingEntry.attributes as any).events && (
                <>
                    <SectionHeader title="已记录事件" />
                    <div className="space-y-2 max-h-60 overflow-y-auto custom-scrollbar">
                        {((editingEntry.attributes as any).events || []).map((evt: any, idx: number) => (
                            <div key={idx} className="p-2 bg-muted/30 rounded-lg text-xs border border-border/30">
                                <div className="flex justify-between items-start">
                                    <span className="font-medium text-teal-400">#{evt.event_order || idx + 1} · {evt.story_time || evt.time || '未标注'}</span>
                                    <span className="text-muted-foreground text-[10px]">{evt.chapter_ref}{evt.chapter_order ? ` · 第${evt.chapter_order}章` : ''}</span>
                                </div>
                                <p className="mt-1 text-foreground/80">{evt.event || evt.summary || evt.name}</p>
                                {evt.characters && evt.characters.length > 0 && (
                                    <div className="flex gap-1 mt-1 flex-wrap">
                                        {evt.characters.map((c: string, i: number) => (
                                            <span key={i} className="px-1.5 py-0.5 bg-primary/10 text-primary rounded text-[10px]">{c}</span>
                                        ))}
                                    </div>
                                )}
                            </div>
                        ))}
                    </div>
                </>
            )}
        </div>
    );

    const renderGenericFormFields = () => (
        <div className="space-y-4">
            <div>
                <label className="block text-sm font-medium mb-1.5">类别</label>
                <select
                    value={modalCategory}
                    onChange={(e) => setModalCategory(e.target.value)}
                    className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50"
                >
                    {categories.map(c => <option key={c.id} value={c.id}>{c.label}</option>)}
                </select>
            </div>
            <FormField label="名称"><FormInput value={genericForm.name} onChange={v => setGenericForm(f => ({ ...f, name: v }))} placeholder="例如：青云山" /></FormField>
            <FormField label="描述"><FormTextarea value={genericForm.description} onChange={v => setGenericForm(f => ({ ...f, description: v }))} placeholder="详细设定描述..." rows={4} /></FormField>
            <FormField label="扩展属性 (JSON)">
                <textarea
                    value={genericForm.attributes}
                    onChange={(e) => setGenericForm(f => ({ ...f, attributes: e.target.value }))}
                    placeholder='{"特征": "值"}'
                    rows={3}
                    className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none font-mono text-sm"
                />
            </FormField>
        </div>
    );

    const isStructuredCategory = ['character', 'relationship', 'plot_thread', 'timeline'].includes(modalCategory);
    const getModalTitle = () => {
        const action = editingEntry ? '编辑' : '新增';
        const label = categoryLabelMap[modalCategory] || '词条';
        return `${action}${label}`;
    };

    return (
        <div className={cn("flex flex-col h-full w-full max-w-6xl mx-auto min-h-0", isMobile ? "py-2" : "py-4")}>
            {/* 顶栏 */}
            <div className={cn("flex flex-shrink-0 gap-4", isMobile ? "flex-col mb-4" : "justify-between items-end mb-8")}>
                <div>
                    <h2 className={cn("font-bold mb-2", isMobile ? "text-2xl" : "text-3xl")}>知识图谱</h2>
                    <p className={cn("text-muted-foreground", isMobile && "text-sm")}>管理小说的世界观模型：人物、地点、伏笔与时间线。</p>
                </div>
                <div className={isMobile ? "grid grid-cols-2 gap-3" : "flex gap-3"}>
                    <button
                        onClick={handleDeduplicate}
                        disabled={isDeduplicating}
                        className={cn(
                            "flex items-center justify-center px-4 py-2 bg-rose-500/10 text-rose-600 dark:text-rose-400 rounded-lg hover:bg-rose-500/20 transition-colors border border-rose-500/20 disabled:opacity-50",
                            isMobile && "col-span-2 text-sm"
                        )}
                    >
                        {isDeduplicating ? <Loader2 className="w-4 h-4 mr-2 animate-spin" /> : <RefreshCw className="w-4 h-4 mr-2" />}
                        {isDeduplicating ? '清理中...' : '清理重复条目'}
                    </button>
                    <button
                        onClick={openRefineModal}
                        className="flex items-center justify-center px-4 py-2 bg-amber-500/10 text-amber-600 dark:text-amber-400 rounded-lg hover:bg-amber-500/20 transition-colors border border-amber-500/20 text-sm"
                    >
                        <Sparkles className="w-4 h-4 mr-2" />
                        AI 智能精炼
                    </button>
                    <button
                        onClick={openAddModal}
                        className="flex items-center justify-center px-4 py-2 bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors shadow-md shadow-primary/20 text-sm"
                    >
                        <Plus className="w-4 h-4 mr-2" />
                        新增词条
                    </button>
                </div>
            </div>

            {/* Tab 切换 */}
            <div className={cn("flex space-x-1 border-b border-border/50 pb-px overflow-x-auto no-scrollbar flex-shrink-0", isMobile ? "mb-4" : "mb-6")}>
                {categories.map((cat) => {
                    const Icon = cat.icon;
                    const isActive = activeTab === cat.id;
                    return (
                        <button
                            key={cat.id}
                            onClick={() => setActiveTab(cat.id)}
                            className={cn(
                                "relative flex items-center transition-colors whitespace-nowrap",
                                isMobile ? "px-3 py-2.5" : "px-4 py-3",
                                isActive ? 'text-foreground font-medium' : 'text-muted-foreground hover:text-foreground/80'
                            )}
                        >
                            <Icon className={`w-4 h-4 mr-1.5 ${cat.color} ${isActive ? 'opacity-100' : 'opacity-60'}`} />
                            <span className="text-sm">{cat.label}</span>
                            {isActive && (
                                <motion.div
                                    layoutId="kb-tab-indicator"
                                    className="absolute bottom-0 left-0 right-0 h-0.5 bg-primary"
                                    initial={false}
                                    transition={{ type: "spring", stiffness: 300, damping: 30 }}
                                />
                            )}
                        </button>
                    );
                })}
            </div>

            {/* 搜索框 */}
            <div className={cn("flex items-center flex-shrink-0", isMobile ? "mb-4" : "mb-6")}>
                <div className={cn("relative w-full", !isMobile && "max-w-md")}>
                    <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-muted-foreground" />
                    <input
                        type="text"
                        placeholder="全局搜索所有分类..."
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        className="w-full bg-background border border-border/50 rounded-xl pl-10 pr-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                    />
                </div>
            </div>

            {/* 卡片列表 */}
            <div className={cn("flex-1 min-h-0 overflow-y-auto no-scrollbar", isMobile ? "pb-3" : "pb-8")}>
            {loading ? (
                <div className="flex items-center justify-center py-20">
                    <Loader2 className="w-8 h-8 animate-spin text-primary" />
                </div>
            ) : (
                <div className={cn("grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3", isMobile ? "gap-3" : "gap-6")}>
                    <AnimatePresence mode="popLayout">
                        {entries.map((item, idx) => {
                            const meta = getCardMeta(item);
                            return (
                                <motion.div
                                    key={item.id}
                                    layout
                                    initial={{ opacity: 0, y: 20 }}
                                    animate={{ opacity: 1, y: 0 }}
                                    exit={{ opacity: 0, scale: 0.9 }}
                                    transition={{ delay: idx * 0.03 }}
                                    whileHover={{ y: -5, scale: 1.02 }}
                                    className={cn("rounded-2xl glass-panel group cursor-pointer", isMobile ? "p-4" : "p-6")}
                                    onClick={() => openEditModal(item)}
                                >
                                    <div className="flex justify-between items-start mb-3">
                                        <h3 className="text-xl font-bold">{item.name}</h3>
                                        <div className="flex gap-1.5 flex-wrap justify-end">
                                            <span className="text-xs px-2.5 py-1 rounded-full bg-primary/10 text-primary border border-primary/20">
                                                {categoryLabelMap[item.category] || item.category}
                                            </span>
                                            {item.status && item.status !== 'confirmed' && (
                                                <span className={`text-xs px-2.5 py-1 rounded-full border ${
                                                    item.status === 'conflicted'
                                                        ? 'bg-red-500/10 text-red-400 border-red-500/20'
                                                        : 'bg-amber-500/10 text-amber-400 border-amber-500/20'
                                                }`}>
                                                    {knowledgeStatusLabel[item.status] || item.status}
                                                </span>
                                            )}
                                        </div>
                                    </div>
                                    {meta && <p className="text-xs text-primary/80 mb-2">{meta}</p>}
                                    <p className="text-muted-foreground text-sm line-clamp-3 leading-relaxed">
                                        {item.description || '暂无描述'}
                                    </p>
                                    <div className={cn(
                                        "mt-6 pt-4 border-t border-border/50 flex justify-between items-center transition-opacity",
                                        isMobile ? "opacity-100" : "opacity-0 group-hover:opacity-100"
                                    )}>
                                        <span className="text-xs text-muted-foreground">
                                            {item.last_updated ? `更新: ${item.last_updated}` : ''}
                                        </span>
                                        <div className="flex gap-2">
                                            <button
                                                onClick={(e) => { e.stopPropagation(); openEditModal(item); }}
                                                className="text-xs text-primary hover:underline flex items-center gap-1"
                                            >
                                                <Edit3 className="w-3 h-3" /> 编辑
                                            </button>
                                            <button
                                                onClick={(e) => { e.stopPropagation(); handleDelete(item.id, item.name); }}
                                                className="text-xs text-red-400 hover:underline flex items-center gap-1"
                                            >
                                                <Trash2 className="w-3 h-3" /> 删除
                                            </button>
                                        </div>
                                    </div>
                                </motion.div>
                            );
                        })}
                    </AnimatePresence>

                    {/* 添加占位卡片 */}
                    <motion.div
                        initial={{ opacity: 0 }}
                        animate={{ opacity: 1 }}
                        transition={{ delay: entries.length * 0.03 }}
                        onClick={openAddModal}
                        className={cn(
                            "rounded-2xl border-2 border-dashed border-border/50 flex flex-col items-center justify-center text-muted-foreground hover:bg-muted/30 hover:border-primary/50 cursor-pointer transition-colors",
                            isMobile ? "p-4 min-h-[120px]" : "p-6 min-h-[160px]"
                        )}
                    >
                        <Plus className="w-8 h-8 mb-2 opacity-50" />
                        <span>点击快速创建新设定</span>
                    </motion.div>
                </div>
            )}
            </div>

            {/* Modal 弹窗 */}
            <AnimatePresence>
                {showModal && (
                    <motion.div
                        className={cn(
                            "fixed inset-0 z-50 flex bg-black/40 backdrop-blur-sm",
                            isMobile ? "items-end justify-center p-3 pb-[calc(0.75rem+env(safe-area-inset-bottom))]" : "items-center justify-center"
                        )}
                        initial={{ opacity: 0 }}
                        animate={{ opacity: 1 }}
                        exit={{ opacity: 0 }}
                        onClick={() => setShowModal(false)}
                    >
                        <motion.div
                            className={cn(
                                "bg-background border border-border rounded-2xl shadow-2xl w-full overflow-hidden flex flex-col",
                                isStructuredCategory ? 'max-w-2xl' : 'max-w-lg',
                                isMobile ? "p-4 max-h-[88vh]" : "p-6 mx-4 max-h-[90vh]"
                            )}
                            initial={{ scale: 0.9, opacity: 0 }}
                            animate={{ scale: 1, opacity: 1 }}
                            exit={{ scale: 0.9, opacity: 0 }}
                            onClick={(e) => e.stopPropagation()}
                        >
                            <div className="flex items-center justify-between mb-4 shrink-0">
                                <h3 className="text-xl font-bold">{getModalTitle()}</h3>
                                <button onClick={() => setShowModal(false)} className="text-muted-foreground hover:text-foreground">
                                    <X className="w-5 h-5" />
                                </button>
                            </div>

                            <div className="flex-1 overflow-y-auto custom-scrollbar">
                                {modalCategory === 'character' && renderCharacterFormFields()}
                                {modalCategory === 'relationship' && renderRelationshipFormFields()}
                                {modalCategory === 'plot_thread' && renderPlotThreadFormFields()}
                                {modalCategory === 'timeline' && renderTimelineFormFields()}
                                {!isStructuredCategory && renderGenericFormFields()}
                            </div>

                            <div className={cn("flex gap-3 mt-4 pt-4 border-t border-border/50 shrink-0", isMobile ? "justify-stretch" : "justify-end")}>
                                <button
                                    onClick={() => setShowModal(false)}
                                    className={cn("px-4 py-2 rounded-lg border border-border hover:bg-muted transition-colors", isMobile && "flex-1")}
                                >
                                    取消
                                </button>
                                <button
                                    onClick={handleSubmit}
                                    disabled={saving}
                                    className={cn("px-4 py-2 rounded-lg bg-primary text-primary-foreground hover:bg-primary/90 transition-colors disabled:opacity-50 flex items-center justify-center gap-2", isMobile && "flex-1")}
                                >
                                    {saving && <Loader2 className="w-4 h-4 animate-spin" />}
                                    {editingEntry ? '保存更改' : '创建词条'}
                                </button>
                            </div>
                        </motion.div>
                    </motion.div>
                )}

                {/* AI 精炼 Modal */}
                {showRefineModal && (
                    <motion.div
                        initial={{ opacity: 0 }}
                        animate={{ opacity: 1 }}
                        exit={{ opacity: 0 }}
                        className="fixed inset-0 z-50 flex items-center justify-center p-4"
                    >
                        <motion.div
                            initial={{ opacity: 0 }}
                            animate={{ opacity: 1 }}
                            exit={{ opacity: 0 }}
                            onClick={() => !isRefining && setShowRefineModal(false)}
                            className="absolute inset-0 bg-background/80 backdrop-blur-sm"
                        />
                        <motion.div
                            initial={{ opacity: 0, scale: 0.95, y: 20 }}
                            animate={{ opacity: 1, scale: 1, y: 0 }}
                            exit={{ opacity: 0, scale: 0.95, y: 20 }}
                            className={cn(
                                "relative w-full max-w-md bg-card border border-border/50 rounded-2xl shadow-2xl overflow-hidden",
                                isMobile && "max-h-[88vh]"
                            )}
                            onClick={e => e.stopPropagation()}
                        >
                            <div className={cn("border-b border-border/50 flex justify-between items-center bg-muted/30", isMobile ? "p-4" : "p-6")}>
                                <h3 className="text-xl font-bold flex items-center">
                                    <Sparkles className="w-5 h-5 mr-2 text-amber-500" />
                                    AI 智能精炼
                                </h3>
                                {!isRefining && (
                                    <button onClick={() => setShowRefineModal(false)} className="text-muted-foreground hover:text-foreground/80 transition-colors">
                                        <X className="w-5 h-5" />
                                    </button>
                                )}
                            </div>

                            <div className={cn("space-y-4 overflow-y-auto custom-scrollbar", isMobile ? "p-4 max-h-[70vh]" : "p-6")}>
                                <p className="text-sm text-muted-foreground leading-relaxed">
                                    AI 将深度分析您勾选的大纲卷次，智能提取角色、势力、物品、地点、人物关系、伏笔和时间线等实体，并自动补全设定。
                                </p>

                                <div className="space-y-3 pt-2">
                                    <label className="text-sm font-bold block text-foreground">选择要扫描的大纲卷：</label>
                                    <div className="max-h-56 overflow-y-auto space-y-2 custom-scrollbar p-3 bg-muted/30 border border-border/50 rounded-xl shadow-inner">
                                        {refineVolumes.map(vol => (
                                            <label key={vol.id} className="flex items-center space-x-3 cursor-pointer p-2.5 hover:bg-background rounded-lg transition-all border border-transparent hover:border-border/60 hover:shadow-sm">
                                                <input
                                                    type="checkbox"
                                                    checked={selectedVolIds.includes(vol.id)}
                                                    onChange={(e) => {
                                                        if (e.target.checked) {
                                                            setSelectedVolIds(prev => [...prev, vol.id]);
                                                        } else {
                                                            setSelectedVolIds(prev => prev.filter(id => id !== vol.id));
                                                        }
                                                    }}
                                                    className="w-4 h-4 rounded text-primary border-border focus:ring-primary/50 transition-shadow"
                                                />
                                                <span className="text-sm font-medium text-foreground/90">{vol.title}</span>
                                            </label>
                                        ))}
                                        {refineVolumes.length === 0 && (
                                            <div className="text-xs text-muted-foreground text-center py-6">
                                                暂无大纲卷数据，请先在「大纲」页面生成大纲。
                                            </div>
                                        )}
                                    </div>
                                </div>

                                {isRefining && (
                                    <div className="pt-4 border-t border-border/50">
                                        <div className="flex items-center text-sm font-medium text-amber-600 dark:text-amber-400 bg-amber-500/10 p-3 rounded-lg border border-amber-500/20">
                                            <RefreshCw className="w-4 h-4 mr-2.5 animate-spin" />
                                            {refineProgress || '正在连接 AI 大模型...'}
                                        </div>
                                    </div>
                                )}

                                <div className={cn("flex pt-5 mt-2", isMobile ? "justify-stretch" : "justify-end")}>
                                    <button
                                        onClick={handleRefine}
                                        disabled={isRefining || selectedVolIds.length === 0}
                                        className={cn(
                                            "px-6 py-2.5 bg-gradient-to-r from-amber-500 to-orange-500 text-white rounded-xl hover:shadow-lg hover:shadow-amber-500/25 transition-all font-bold text-sm disabled:opacity-50 disabled:cursor-not-allowed flex items-center justify-center",
                                            isMobile && "w-full"
                                        )}
                                    >
                                        {isRefining ? '精炼中...' : '开始精炼'}
                                    </button>
                                </div>
                            </div>
                        </motion.div>
                    </motion.div>
                )}
            </AnimatePresence>
        </div>
    );
}
