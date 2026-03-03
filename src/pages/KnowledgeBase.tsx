import { useState, useEffect, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { Users, Map, Package, Clock, Plus, Search, X, Edit3, Trash2, Loader2, Globe, Link, Shield, Zap, Sparkles, RefreshCw } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useAppStore } from '../store';

// 与 Rust KnowledgeEntryData 对齐的类型
interface KnowledgeEntry {
    id: string;
    category: string;
    name: string;
    description: string;
    attributes: Record<string, unknown>;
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
];

// 空表单模板
const emptyForm = { name: '', description: '', category: 'character', attributes: '{}' };

/**
 * 知识库管理页面
 * 通过 Rust 后端实现真实 YAML 文件 CRUD
 */
export function KnowledgeBase() {
    const { projectPath, llmEndpoint, llmApiKey, llmModel } = useAppStore();
    const [activeTab, setActiveTab] = useState('character');
    const [searchQuery, setSearchQuery] = useState('');
    const [entries, setEntries] = useState<KnowledgeEntry[]>([]);
    const [loading, setLoading] = useState(false);

    // Modal 状态
    const [showModal, setShowModal] = useState(false);
    const [editingEntry, setEditingEntry] = useState<KnowledgeEntry | null>(null);
    const [form, setForm] = useState(emptyForm);
    const [saving, setSaving] = useState(false);

    // AI 精炼状态
    const [showRefineModal, setShowRefineModal] = useState(false);
    const [refineVolumes, setRefineVolumes] = useState<{ id: string, title: string }[]>([]);
    const [selectedVolIds, setSelectedVolIds] = useState<string[]>([]);
    const [isRefining, setIsRefining] = useState(false);
    const [refineProgress, setRefineProgress] = useState<string>('');

    // 加载数据
    const loadEntries = useCallback(async () => {
        if (!projectPath) return;
        setLoading(true);
        try {
            if (searchQuery.trim()) {
                const results = await invoke<KnowledgeEntry[]>('search_knowledge', {
                    projectPath,
                    query: searchQuery,
                    category: activeTab,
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
        setForm({ ...emptyForm, category: activeTab });
        setShowModal(true);
    };

    // 打开编辑 Modal
    const openEditModal = (entry: KnowledgeEntry) => {
        setEditingEntry(entry);
        setForm({
            name: entry.name,
            description: entry.description,
            category: entry.category,
            attributes: JSON.stringify(entry.attributes, null, 2),
        });
        setShowModal(true);
    };

    // 提交表单 (新增 or 更新)
    const handleSubmit = async () => {
        if (!projectPath || !form.name.trim()) return;
        setSaving(true);
        try {
            let parsedAttrs: Record<string, unknown> = {};
            try { parsedAttrs = JSON.parse(form.attributes); } catch { /* 忽略解析错误 */ }

            if (editingEntry) {
                await invoke('update_knowledge_entry', {
                    projectPath,
                    entryId: editingEntry.id,
                    name: form.name,
                    description: form.description,
                    category: form.category,
                    attributes: parsedAttrs,
                });
            } else {
                await invoke('add_knowledge_entry', {
                    projectPath,
                    category: form.category,
                    name: form.name,
                    description: form.description,
                    attributes: parsedAttrs,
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

    // 删除条目
    const handleDelete = async (entryId: string) => {
        if (!projectPath) return;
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
            alert("请先选择一个项目路径！");
            return;
        }
        try {
            const res = await invoke<any>('load_outline', { projectPath });
            if (res.success && res.data) {
                try {
                    const parsedData = JSON.parse(res.data);
                    // parsedData is OutlineData which has a 'volumes' array
                    const volumesData = parsedData.volumes || [];
                    const vols = volumesData.map((v: any) => ({ id: v.id, title: v.title }));
                    setRefineVolumes(vols);
                    setSelectedVolIds(vols.map((v: any) => v.id)); // 默认全选
                    setShowRefineModal(true);
                } catch (parseErr) {
                    console.error('解析大纲数据失败:', parseErr);
                    alert("解析大纲数据失败: " + String(parseErr));
                }
            } else {
                console.error('获取大纲失败或数据为空:', res);
                alert("获取大纲失败或数据为空: " + (res.error || "未知错误"));
            }
        } catch (e) {
            console.error('获取大纲接口调用失败', e);
            alert("获取大纲接口调用失败: " + String(e));
        }
    };

    // 执行 AI 精炼
    const handleRefine = async () => {
        if (!projectPath || selectedVolIds.length === 0) {
            alert('请至少选择一卷');
            return;
        }

        if (!llmApiKey) {
            alert('请先在设置页配置大模型 API Key！');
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
                endpoint: llmEndpoint || 'https://api.openai.com/v1/chat/completions',
                apiKey: llmApiKey || '',
                model: llmModel || 'gpt-3.5-turbo'
            });

            if (res.success) {
                alert(res.data);
                await loadEntries();
                setShowRefineModal(false);
            } else {
                alert('精炼失败: ' + res.error);
            }
        } catch (e) {
            alert('请求出错: ' + e);
        } finally {
            setIsRefining(false);
            if (unlisten!) unlisten();
            setRefineProgress('');
        }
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

    const tabLabel = categories.find(c => c.id === activeTab)?.label ?? '条目';

    return (
        <div className="flex flex-col h-full w-full max-w-6xl mx-auto py-4">
            {/* 顶栏 */}
            <div className="flex justify-between items-end mb-8">
                <div>
                    <h2 className="text-3xl font-bold mb-2">知识图谱</h2>
                    <p className="text-muted-foreground">管理小说的世界观模型：人物、地点与事件。</p>
                </div>
                <div className="flex gap-3">
                    <button
                        onClick={openRefineModal}
                        className="flex items-center px-4 py-2 bg-amber-500/10 text-amber-600 dark:text-amber-400 rounded-lg hover:bg-amber-500/20 transition-colors border border-amber-500/20"
                    >
                        <Sparkles className="w-4 h-4 mr-2" />
                        AI 智能精炼
                    </button>
                    <button
                        onClick={openAddModal}
                        className="flex items-center px-4 py-2 bg-primary text-primary-foreground rounded-lg hover:bg-primary/90 transition-colors shadow-md shadow-primary/20"
                    >
                        <Plus className="w-4 h-4 mr-2" />
                        新增词条
                    </button>
                </div>
            </div>

            {/* Tab 切换 */}
            <div className="flex space-x-2 mb-6 border-b border-border/50 pb-px">
                {categories.map((cat) => {
                    const Icon = cat.icon;
                    const isActive = activeTab === cat.id;
                    return (
                        <button
                            key={cat.id}
                            onClick={() => setActiveTab(cat.id)}
                            className={`relative px-6 py-3 flex items-center transition-colors ${isActive ? 'text-foreground font-medium' : 'text-muted-foreground hover:text-foreground/80'}`}
                        >
                            <Icon className={`w-4 h-4 mr-2 ${cat.color} ${isActive ? 'opacity-100' : 'opacity-60'}`} />
                            {cat.label}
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
            <div className="flex items-center mb-6">
                <div className="relative w-full max-w-md">
                    <Search className="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-muted-foreground" />
                    <input
                        type="text"
                        placeholder={`在${tabLabel}中搜索...`}
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        className="w-full bg-background border border-border/50 rounded-xl pl-10 pr-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                    />
                </div>
            </div>

            {/* 卡片列表 */}
            {loading ? (
                <div className="flex items-center justify-center py-20">
                    <Loader2 className="w-8 h-8 animate-spin text-primary" />
                </div>
            ) : (
                <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-6 overflow-y-auto pb-8 no-scrollbar">
                    <AnimatePresence mode="popLayout">
                        {entries.map((item, idx) => (
                            <motion.div
                                key={item.id}
                                layout
                                initial={{ opacity: 0, y: 20 }}
                                animate={{ opacity: 1, y: 0 }}
                                exit={{ opacity: 0, scale: 0.9 }}
                                transition={{ delay: idx * 0.03 }}
                                whileHover={{ y: -5, scale: 1.02 }}
                                className="p-6 rounded-2xl glass-panel group cursor-pointer"
                            >
                                <div className="flex justify-between items-start mb-4">
                                    <h3 className="text-xl font-bold">{item.name}</h3>
                                    <span className="text-xs px-2.5 py-1 rounded-full bg-primary/10 text-primary border border-primary/20">
                                        {item.category}
                                    </span>
                                </div>
                                <p className="text-muted-foreground text-sm line-clamp-3 leading-relaxed">
                                    {item.description || '暂无描述'}
                                </p>
                                <div className="mt-6 pt-4 border-t border-border/50 flex justify-between items-center opacity-0 group-hover:opacity-100 transition-opacity">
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
                                            onClick={(e) => { e.stopPropagation(); handleDelete(item.id); }}
                                            className="text-xs text-red-400 hover:underline flex items-center gap-1"
                                        >
                                            <Trash2 className="w-3 h-3" /> 删除
                                        </button>
                                    </div>
                                </div>
                            </motion.div>
                        ))}
                    </AnimatePresence>

                    {/* 添加占位卡片 */}
                    <motion.div
                        initial={{ opacity: 0 }}
                        animate={{ opacity: 1 }}
                        transition={{ delay: entries.length * 0.03 }}
                        onClick={openAddModal}
                        className="p-6 rounded-2xl border-2 border-dashed border-border/50 flex flex-col items-center justify-center text-muted-foreground hover:bg-muted/30 hover:border-primary/50 cursor-pointer transition-colors min-h-[160px]"
                    >
                        <Plus className="w-8 h-8 mb-2 opacity-50" />
                        <span>点击快速创建新设定</span>
                    </motion.div>
                </div>
            )}

            {/* Modal 弹窗 */}
            <AnimatePresence>
                {showModal && (
                    <motion.div
                        className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 backdrop-blur-sm"
                        initial={{ opacity: 0 }}
                        animate={{ opacity: 1 }}
                        exit={{ opacity: 0 }}
                        onClick={() => setShowModal(false)}
                    >
                        <motion.div
                            className="bg-background border border-border rounded-2xl shadow-2xl w-full max-w-lg p-6 mx-4"
                            initial={{ scale: 0.9, opacity: 0 }}
                            animate={{ scale: 1, opacity: 1 }}
                            exit={{ scale: 0.9, opacity: 0 }}
                            onClick={(e) => e.stopPropagation()}
                        >
                            <div className="flex items-center justify-between mb-6">
                                <h3 className="text-xl font-bold">
                                    {editingEntry ? '编辑词条' : '新增词条'}
                                </h3>
                                <button onClick={() => setShowModal(false)} className="text-muted-foreground hover:text-foreground">
                                    <X className="w-5 h-5" />
                                </button>
                            </div>

                            <div className="space-y-4">
                                {/* 类别 */}
                                <div>
                                    <label className="block text-sm font-medium mb-1.5">类别</label>
                                    <select
                                        value={form.category}
                                        onChange={(e) => setForm(f => ({ ...f, category: e.target.value }))}
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50"
                                    >
                                        {categories.map(c => (
                                            <option key={c.id} value={c.id}>{c.label}</option>
                                        ))}
                                    </select>
                                </div>

                                {/* 名称 */}
                                <div>
                                    <label className="block text-sm font-medium mb-1.5">名称</label>
                                    <input
                                        type="text"
                                        value={form.name}
                                        onChange={(e) => setForm(f => ({ ...f, name: e.target.value }))}
                                        placeholder="例如：李青云"
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50"
                                    />
                                </div>

                                {/* 描述 */}
                                <div>
                                    <label className="block text-sm font-medium mb-1.5">描述</label>
                                    <textarea
                                        value={form.description}
                                        onChange={(e) => setForm(f => ({ ...f, description: e.target.value }))}
                                        placeholder="详细设定描述..."
                                        rows={4}
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
                                    />
                                </div>

                                {/* 扩展属性 (JSON) */}
                                <div>
                                    <label className="block text-sm font-medium mb-1.5">扩展属性 (JSON)</label>
                                    <textarea
                                        value={form.attributes}
                                        onChange={(e) => setForm(f => ({ ...f, attributes: e.target.value }))}
                                        placeholder='{"性格": "坚韧", "武器": "长剑"}'
                                        rows={3}
                                        className="w-full bg-background border border-border rounded-lg px-3 py-2 focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none font-mono text-sm"
                                    />
                                </div>
                            </div>

                            <div className="flex justify-end gap-3 mt-6">
                                <button
                                    onClick={() => setShowModal(false)}
                                    className="px-4 py-2 rounded-lg border border-border hover:bg-muted transition-colors"
                                >
                                    取消
                                </button>
                                <button
                                    onClick={handleSubmit}
                                    disabled={saving || !form.name.trim()}
                                    className="px-4 py-2 rounded-lg bg-primary text-primary-foreground hover:bg-primary/90 transition-colors disabled:opacity-50 flex items-center gap-2"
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
                            className="relative w-full max-w-md bg-card border border-border/50 rounded-2xl shadow-2xl overflow-hidden"
                            onClick={e => e.stopPropagation()}
                        >
                            <div className="p-6 border-b border-border/50 flex justify-between items-center bg-muted/30">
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

                            <div className="p-6 space-y-4">
                                <p className="text-sm text-muted-foreground leading-relaxed">
                                    AI 将深度分析您勾选的大纲卷次，智能提取并在下方进度条提示**未被收录**的角色、势力、物品和地点等实体，并为您自动补全详细设定。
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

                                <div className="flex justify-end pt-5 mt-2">
                                    <button
                                        onClick={handleRefine}
                                        disabled={isRefining || selectedVolIds.length === 0}
                                        className="px-6 py-2.5 bg-gradient-to-r from-amber-500 to-orange-500 text-white rounded-xl hover:shadow-lg hover:shadow-amber-500/25 transition-all font-bold text-sm disabled:opacity-50 disabled:cursor-not-allowed flex items-center"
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
