import React, { useState, useEffect, useCallback } from 'react';
import { motion } from 'framer-motion';
import { Save, FileEdit, GripVertical, Settings2, Plus, CornerDownRight, FileText, Loader2, Package, Sparkles } from 'lucide-react';
import { cn } from '../lib/utils';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/core';
import { useAppStore } from '../store';
import { showToast } from '../components/ui/ToastContainer';
import { getFallbackEndpoint, getFallbackModel, longContextMaxTokens } from '../lib/llmProviders';

/**
 * 健壮的 JSON 数组解析器：多策略容错
 * 处理模型输出中常见的格式问题（多余文字、中文标点、未闭合括号等）
 */
function robustParseJsonArray(raw: string): any[] {
    // 策略 1: 提取 ```json ... ``` 代码块
    const fenceMatch = raw.match(/```json\s*\n?([\s\S]*?)\n?\s*```/);
    const candidate = fenceMatch ? fenceMatch[1].trim() : raw;

    // 策略 2: 用正则提取最外层 [...]
    const arrMatch = candidate.match(/\[[\s\S]*\]/);
    let jsonStr = arrMatch ? arrMatch[0] : candidate;

    // 清洗常见问题
    jsonStr = jsonStr
        .replace(/```json/g, '').replace(/```/g, '')  // 残留 fence
        .replace(/，/g, ',')     // 中文逗号
        .replace(/：/g, ':')     // 中文冒号
        .replace(/"/g, '"').replace(/"/g, '"')  // 中文引号
        .replace(/[\x00-\x1f]/g, (ch) => ch === '\n' || ch === '\r' || ch === '\t' ? ch : '') // 控制字符
        .trim();

    // 确保首尾是 []
    if (!jsonStr.startsWith('[')) jsonStr = '[' + jsonStr;
    if (!jsonStr.endsWith(']')) {
        // 尝试截断到最后一个 }] 或 } 并补 ]
        const lastBrace = jsonStr.lastIndexOf('}');
        if (lastBrace > 0) {
            jsonStr = jsonStr.substring(0, lastBrace + 1) + ']';
        }
    }

    try {
        const parsed = JSON.parse(jsonStr);
        if (Array.isArray(parsed)) return parsed;
    } catch { /* fall through */ }

    // 策略 3: 尝试去除尾部不完整的对象后再解析
    // 常见情况：最后一个对象被截断
    const lastCompleteObj = jsonStr.lastIndexOf('},');
    if (lastCompleteObj > 0) {
        const truncated = jsonStr.substring(0, lastCompleteObj + 1) + ']';
        try {
            const parsed = JSON.parse(truncated);
            if (Array.isArray(parsed)) return parsed;
        } catch { /* fall through */ }
    }

    // 策略 4: 逐对象提取
    const objects: any[] = [];
    const objRegex = /\{[^{}]*\}/g;
    let m;
    while ((m = objRegex.exec(jsonStr)) !== null) {
        try {
            objects.push(JSON.parse(m[0]));
        } catch { /* skip malformed */ }
    }
    if (objects.length > 0) return objects;

    throw new Error('无法从模型输出中解析 JSON 数组');
}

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

export function OutlineEditor() {
    const { projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, setActivePanel, setPendingChapterId } = useAppStore();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const [outline, setOutline] = useState<OutlineNode[]>([]);
    const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
    const [loading, setLoading] = useState(false);
    const [saving, setSaving] = useState(false);

    // AI 辅助状态
    const [isGeneratingAI, setIsGeneratingAI] = useState(false);
    const unlistenRef = React.useRef<(() => void) | null>(null);
    const unlistenDoneRef = React.useRef<(() => void) | null>(null);

    // 表单状态用于受控输入
    const [editedTitle, setEditedTitle] = useState('');
    const [editedSummary, setEditedSummary] = useState('');
    const [editedCustomReqs, setEditedCustomReqs] = useState('');

    const loadOutline = useCallback(async () => {
        if (!projectPath) return;
        setLoading(true);
        try {
            const res = await invoke<any>('load_outline', { projectPath });
            if (res.success && res.data !== 'null') {
                const data: OutlineData = JSON.parse(res.data);

                // 递归添加默认展开状态
                const addExpandState = (nodes: OutlineNode[]): OutlineNode[] => {
                    return nodes.map(n => ({
                        ...n,
                        isExpanded: n.level === 1, // 默认展开第一层 (卷)
                        children: n.children ? addExpandState(n.children) : []
                    }));
                };

                setOutline(addExpandState(data.volumes || []));

                if (data.volumes && data.volumes.length > 0 && !selectedNodeId) {
                    setSelectedNodeId(data.volumes[0].id);
                }
            } else {
                setOutline([]);
            }
        } catch (err) {
            console.error('加载大纲失败:', err);
        } finally {
            setLoading(false);
        }
    }, [projectPath]);

    useEffect(() => {
        loadOutline();
    }, [loadOutline]);

    const selectedNode = validateAndGetSelectedNode(outline, selectedNodeId);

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

    const handleAIGenerateSummary = async () => {
        if (!llmApiKey) { alert('请先配置大模型 API Key'); return; }
        if (!selectedNode) return;

        setIsGeneratingAI(true);
        // 不再追加，直接清空原本内容，实现“替换”效果
        setEditedSummary('');

        const parentNode = getParentNode(outline, selectedNode.id);

        let prompt = `你是一个专业的小说大纲策划。请帮我扩写以下剧情摘要。`;
        if (selectedNode.level === 1) {
            prompt += `\n这是第几卷：${selectedNode.title}\n目前的想法是：${editedSummary || '无'}\n请帮我细化这一卷的详细剧情概述（500字左右），包含起承转合。直接输出正文，不要有任何废话。`;
        } else if (selectedNode.level === 2) {
            prompt += `\n这章所在卷：${parentNode?.title}, 卷概要：${parentNode?.summary}\n本章标题：${selectedNode.title}\n目前的想法是：${editedSummary || '无'}\n请帮我详细写出这一章的具体剧情事件、出场人物和场景转换（如果提供的信息极少，请发挥你的创意铺垫前情），直接输出正文，不要有前后套话。`;
        } else {
            prompt += `\n这是细分小节：${selectedNode.title}\n目前的想法是：${editedSummary || '无'}\n请帮我进一步扩写，直接输出内容。`;
        }

        prompt += `\n请在最后，附带一段 JSON 格式的知识库提取（提取你新编排的人物、势力等），用 \`\`\`json 块包裹，键名为 new_characters, new_relationships, new_factions, new_system_rules, new_locations, new_items, new_historical_events, new_worldview_elements，值为包含 name 和 description 的对象数组。格式必须是纯正 JSON。`;

        try {
            let fullRes = '';
            unlistenRef.current = await listen<string>('chat-token', (event) => {
                setEditedSummary(prev => prev + event.payload);
                fullRes += event.payload;
            });

            unlistenDoneRef.current = await listen<string>('chat-done', () => {
                setIsGeneratingAI(false);
                if (unlistenRef.current) unlistenRef.current();
                if (unlistenDoneRef.current) unlistenDoneRef.current();
                extractAndSaveKnowledge(fullRes);
            });

            const res = await invoke<any>('chat_stream', {
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                messages: [{ role: 'user', content: prompt }],
                temperature: 0.7,
                maxTokens: longContextMaxTokens(llmLongContextEnabled, 2048),
            });

            if (!res.success) {
                alert('生成失败: ' + res.error);
                setIsGeneratingAI(false);
            }
        } catch (err) {
            console.error(err);
            setIsGeneratingAI(false);
            alert('请求异常: ' + err);
        }
    };

    // Tier 1: 卷大纲深化，并在此阶段执行实体提取 (Entity Extraction)
    const handleVolumeDeepen = async () => {
        if (!llmApiKey) { alert('请先配置模型 Key'); return; }
        if (!selectedNode || selectedNode.level !== 1) return;

        setIsGeneratingAI(true);
        setEditedSummary(''); // 替换模式：清空旧大纲

        const prompt = `你是一个顶级小说架构师。当前正在构思第 ${outline.indexOf(selectedNode) + 1} 卷：${selectedNode.title}\n作者目前的想法是：${editedSummary || '按常规套路推进'}\n\n请帮我详细输出这卷的核心剧情弧光，包含【开篇引入】、【核心冲突发现】、【高潮事件】、【全卷收口】。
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

        let fullRes = '';
        try {
            unlistenRef.current = await listen<string>('chat-token', (event) => {
                setEditedSummary(prev => prev + event.payload);
                fullRes += event.payload;
            });

            unlistenDoneRef.current = await listen<string>('chat-done', () => {
                setIsGeneratingAI(false);
                if (unlistenRef.current) unlistenRef.current();
                if (unlistenDoneRef.current) unlistenDoneRef.current();
                // 尝试提取 JSON 入库
                extractAndSaveKnowledge(fullRes);
            });

            invoke<any>('chat_stream', {
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                messages: [{ role: 'user', content: prompt }],
                temperature: 0.7,
                maxTokens: longContextMaxTokens(llmLongContextEnabled, 3000),
            });
        } catch (err) {
            console.error(err);
            setIsGeneratingAI(false);
        }
    };

    const extractAndSaveKnowledge = async (text: string) => {
        if (!projectPath) return;
        const match = text.match(/```json\n([\s\S]*?)\n```/) || text.match(/{[\s\S]*"new_characters"[\s\S]*}/);
        if (!match) return;
        try {
            const data = JSON.parse(match[1] || match[0]);

            // 封装一个小的通用存库方法
            const saveEntities = async (arr: any[], category: string) => {
                if (!Array.isArray(arr)) return;
                for (const item of arr) {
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
            console.log('知识库自动提取入库成功!');

        } catch (e) {
            console.error("解析实体 JSON 失败", e);
        }
    };

    const [isBatchGenerating, setIsBatchGenerating] = useState(false);
    const [batchProgress, setBatchProgress] = useState({ current: 0, total: 0 });
    const [skipExistingSummaries, setSkipExistingSummaries] = useState(false);

    // Tier 2: 批量生成章纲 (按批次分段生成，避免 Token 超长导致 JSON 截断)
    const handleBatchGenerateChapters = async () => {
        if (!llmApiKey || !projectPath) return;
        if (!selectedNode || selectedNode.level !== 1) return;
        if (!selectedNode.children || selectedNode.children.length === 0) {
            alert('该卷下没有章节节点，请先添加子节点');
            return;
        }

        setIsBatchGenerating(true);
        const allChildren = selectedNode.children;
        // 过滤掉已有摘要的章节（如果启用了跳过选项）
        const children = skipExistingSummaries
            ? allChildren.filter(c => !c.summary || !c.summary.trim())
            : allChildren;
        if (children.length === 0) {
            alert('所有章节已有摘要，无需生成');
            setIsBatchGenerating(false);
            return;
        }
        const totalChapters = children.length;
        setBatchProgress({ current: 0, total: totalChapters });

        try {
            // 获取最新知识库上下文 (以势力和体系为主)
            const factions = await invoke<any[]>('list_knowledge_entries', { projectPath, category: 'faction' }).catch(() => []);
            const rules = await invoke<any[]>('list_knowledge_entries', { projectPath, category: 'system_rule' }).catch(() => []);
            const contextStr = `已知势力：${factions.map(f => f.name).join(',')}。核心体系：${rules.map(r => r.name).join(',')}`;

            const BATCH_SIZE = 20; // 降低批次大小以防断片
            let previousSummariesContext = ""; // 用于让下一批次衔接前一批次

            for (let i = 0; i < totalChapters; i += BATCH_SIZE) {
                const batchChildren = children.slice(i, i + BATCH_SIZE);
                const currentBatchSize = batchChildren.length;
                const startIndex = i + 1;
                const endIndex = i + currentBatchSize;

                const prompt = `作为小说策划，请根据卷概要及已有背景，为本卷的第 ${startIndex} 到第 ${endIndex} 章生成剧情摘要。
卷概要：${editedSummary || selectedNode.summary}
当前世界知识辅助：${contextStr}
${previousSummariesContext ? `前序章节回顾：\n${previousSummariesContext}\n请紧接着上面的剧情继续推演。` : ''}

你必须且只能返回一个纯 JSON 数组，禁止输出任何解释、标题、代码围栏或额外文字。
数组必须恰好包含 ${currentBatchSize} 个对象，每个对象的字段如下：
- chapter_index: 章节序号（从 ${startIndex} 递增到 ${endIndex}）
- summary: 本章剧情摘要（string）
- key_events: 关键事件列表（string[]）
- characters_involved: 出场人物列表（string[]）

所有字符串中的双引号必须用 \\" 转义，禁止使用中文引号。
示例（仅展示格式，请生成完整 ${currentBatchSize} 个）：
[{"chapter_index":${startIndex},"summary":"剧情...","key_events":["事件"],"characters_involved":["人物"]}]`;

                // 包装在一个 Promise 里方便 await 这个流的过程
                await new Promise<void>(async (resolve, reject) => {
                    let fullText = "";
                    const unlistenText = await listen<string>('chat-token', (event) => {
                        fullText += event.payload;
                    });

                    const unlistenEnd = await listen<string>('chat-done', async () => {
                        unlistenText(); unlistenEnd();
                        try {
                            const updates = robustParseJsonArray(fullText);

                            const nodeUpdates = batchChildren.map((child, localIdx) => {
                                const absoluteIdx = i + localIdx + 1;
                                const generated = updates.find((u: any) => u.chapter_index === absoluteIdx) || updates[localIdx];
                                return {
                                    chapter_id: child.id,
                                    summary: generated ? generated.summary : '',
                                    key_events: generated ? generated.key_events : [],
                                    characters_involved: generated ? generated.characters_involved : []
                                };
                            });

                            await invoke('batch_update_chapter_summaries', {
                                projectPath,
                                updates: nodeUpdates
                            });

                            // 取本批次最后 3 章摘要作为前序上下文
                            const lastFew = nodeUpdates.slice(-3).map(u => u.summary).join(' | ');
                            previousSummariesContext = `...最后发生的剧情：${lastFew}`;

                            setBatchProgress(prev => ({ ...prev, current: prev.current + currentBatchSize }));
                            resolve();
                        } catch (e) {
                            console.error("解析批次章纲失败, 原文:", fullText.substring(0, 500));
                            // 跳过失败批次而非中断整个流程
                            showToast(`第 ${startIndex}-${endIndex} 章解析失败，已跳过`, 'warning');
                            setBatchProgress(prev => ({ ...prev, current: prev.current + currentBatchSize }));
                            resolve(); // 继续下一批次
                        }
                    });

                    invoke<any>('chat_stream', {
                        endpoint: fallbackEndpoint,
                        apiKey: llmApiKey,
                        model: llmModel || fallbackModel,
                        proxyEnabled: llmProxyEnabled,
                        proxyUrl: llmProxyUrl,
                        llmDebugEnabled,
                        llmLongContextEnabled,
                        messages: [
                            { role: 'system', content: '你是一个小说策划助手。你必须直接输出合法的原始 JSON 数组，禁止使用 Markdown 格式、代码围栏或任何非 JSON 文字。' },
                            { role: 'user', content: prompt }
                        ],
                        temperature: 0.7,
                        maxTokens: longContextMaxTokens(llmLongContextEnabled, 3000),
                    }).catch(reject);
                });
            } // end for

            // 所有批次完成
            await loadOutline();
            alert('全卷章纲批量生成并绑定成功！');
            setIsBatchGenerating(false);

        } catch (err) {
            console.error(err);
            alert('批量生成请求失败或中途中断: ' + err);
            setIsBatchGenerating(false);
        }
    };

    // Tier 2.5: 批量生成章名 (根据已有的章节摘要生成富有悬念感的标题)
    const [isBatchNaming, setIsBatchNaming] = useState(false);
    const [namingProgress, setNamingProgress] = useState({ current: 0, total: 0 });

    const handleBatchGenerateChapterTitles = async () => {
        if (!llmApiKey || !projectPath) return;
        if (!selectedNode || selectedNode.level !== 1) return;
        if (!selectedNode.children || selectedNode.children.length === 0) {
            alert('该卷下没有章节节点');
            return;
        }

        const children = selectedNode.children;
        const totalChapters = children.length;

        // 检查是否有摘要
        const hasSummaries = children.some(c => c.summary && c.summary.trim());
        if (!hasSummaries) {
            alert('请先生成章纲摘要（Tier 2），然后再来命名章节');
            return;
        }

        setIsBatchNaming(true);
        setNamingProgress({ current: 0, total: totalChapters });

        try {
            const BATCH_SIZE = 30;

            for (let i = 0; i < totalChapters; i += BATCH_SIZE) {
                const batchChildren = children.slice(i, i + BATCH_SIZE);
                const startIndex = i + 1;

                const chapterList = batchChildren.map((child, idx) =>
                    `第${startIndex + idx}章: ${child.summary || '（暂无摘要）'}`
                ).join('\n');

                const prompt = `请根据以下章节剧情摘要，为每一章生成一个富有悬念感、意境感的章节标题（4~10个字）。

卷名: ${selectedNode.title}
${chapterList}

你必须且只能返回一个纯 JSON 数组，禁止输出任何解释、标题、代码围栏或额外文字。
数组必须恰好包含 ${batchChildren.length} 个对象，每个对象仅有两个字段：
- chapter_index: 章节序号（从 ${startIndex} 递增）
- title: 章节标题（string，4~10个中文字）

示例：[{"chapter_index":${startIndex},"title":"龙墟之下"}]`;

                await new Promise<void>(async (resolve, reject) => {
                    let fullText = "";
                    const unlistenText = await listen<string>('chat-token', (event) => {
                        fullText += event.payload;
                    });

                    const unlistenEnd = await listen<string>('chat-done', async () => {
                        unlistenText(); unlistenEnd();
                        try {
                            const updates = robustParseJsonArray(fullText);

                            const titleUpdates = batchChildren.map((child, localIdx) => {
                                const absoluteIdx = i + localIdx + 1;
                                const generated = updates.find((u: any) => u.chapter_index === absoluteIdx) || updates[localIdx];
                                return {
                                    chapter_id: child.id,
                                    title: generated ? generated.title : child.title
                                };
                            });

                            await invoke('batch_update_chapter_titles', {
                                projectPath,
                                    updates: titleUpdates
                                });

                                setNamingProgress(prev => ({ ...prev, current: prev.current + batchChildren.length }));
                                resolve();
                        } catch (e) {
                            console.error("解析批次章名失败, 原文:", fullText.substring(0, 500));
                            showToast(`第 ${startIndex} 章起的章名解析失败，已跳过`, 'warning');
                            setNamingProgress(prev => ({ ...prev, current: prev.current + batchChildren.length }));
                            resolve();
                        }
                    });

                    invoke<any>('chat_stream', {
                        endpoint: fallbackEndpoint,
                        apiKey: llmApiKey,
                        model: llmModel || fallbackModel,
                        proxyEnabled: llmProxyEnabled,
                        proxyUrl: llmProxyUrl,
                        llmDebugEnabled,
                        llmLongContextEnabled,
                        messages: [
                            { role: 'system', content: '你是一个小说命名助手。你必须直接输出合法的原始 JSON 数组，禁止使用 Markdown 格式、代码围栏或任何非 JSON 文字。' },
                            { role: 'user', content: prompt }
                        ],
                        temperature: 0.8,
                        maxTokens: longContextMaxTokens(llmLongContextEnabled, 2000, 16384),
                    }).catch(reject);
                });
            }

            await loadOutline();
            alert('全卷章名生成成功！');
            setIsBatchNaming(false);

        } catch (err) {
            console.error(err);
            alert('批量章名生成失败: ' + err);
            setIsBatchNaming(false);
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
                title: editedTitle,
                summary: editedSummary,
                status: selectedNode.status,
                keyEvents: selectedNode.key_events,
                charactersInvolved: selectedNode.characters_involved,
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
            }
        } catch (err) {
            console.error('保存节点失败:', err);
        } finally {
            setSaving(false);
        }
    };

    const saveFullOutline = async (newOutline: OutlineNode[]) => {
        if (!projectPath) return;
        setSaving(true);
        try {
            const data: OutlineData = {
                title: '小说大纲',
                total_target_chapters: 100, // could make it dynamic later
                volumes: newOutline.map(v => {
                    const cleanNode = (node: OutlineNode): OutlineNode => {
                        const { isExpanded, ...rest } = node;
                        return { ...rest, children: rest.children?.map(cleanNode) };
                    };
                    return cleanNode(v);
                })
            };
            await invoke('save_outline', {
                projectPath,
                outlineJson: JSON.stringify(data)
            });
        } catch (err) {
            console.error('保存大纲树失败:', err);
        } finally {
            setSaving(false);
        }
    };

    const handleAddVolume = () => {
        const newVol: OutlineNode = {
            id: crypto.randomUUID(),
            level: 1,
            title: `第 ${outline.length + 1} 卷`,
            summary: '',
            status: 'not_started',
            key_events: [],
            characters_involved: [],
            children: [],
            isExpanded: true
        };
        const newOutline = [...outline, newVol];
        setOutline(newOutline);
        saveFullOutline(newOutline);
        setSelectedNodeId(newVol.id);
    };

    const handleAddChildNode = () => {
        if (!selectedNode || selectedNode.level >= 3) return;

        const newLevel = selectedNode.level + 1;
        const newTitle = newLevel === 2 ? `新章节` : `新小节`;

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
        setOutline(newOutline);
        saveFullOutline(newOutline);
        setSelectedNodeId(newNode.id);
    };

    const handleDeleteNode = () => {
        if (!selectedNode) return;
        if (!confirm(`确定要删除 "${selectedNode.title}" 及其所有子节点吗？`)) return;

        const deleteRecursive = (nodes: OutlineNode[]): OutlineNode[] => {
            return nodes
                .filter(n => n.id !== selectedNode.id)
                .map(n => ({
                    ...n,
                    children: n.children ? deleteRecursive(n.children) : []
                }));
        };

        const newOutline = deleteRecursive(outline);
        setOutline(newOutline);
        saveFullOutline(newOutline);
        setSelectedNodeId(null);
    };

    // 递归渲染的大纲树组件
    const renderTree = (nodes: OutlineNode[], parentChildren?: OutlineNode[]) => {
        return nodes.map((node) => {
            const chapNumber = node.level === 2 && parentChildren ? parentChildren.filter(c => c.level === 2).indexOf(node) + 1 : 0;
            const displayTitle = node.level === 2 && chapNumber > 0 ? `第${chapNumber}章 ${node.title}` : node.title;
            return (
                <div key={node.id} className="w-full">
                    <button
                        onClick={() => setSelectedNodeId(node.id)}
                        className={cn(
                            "w-full text-left flex items-center px-2 py-2.5 rounded-lg transition-colors group cursor-pointer",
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
                            {renderTree(node.children, node.children)}
                        </motion.div>
                    )}
                </div>
            );
        });
    };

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
        <div className="h-full flex flex-col gap-4">
            {/* 顶部全局进度条 */}
            {(isBatchGenerating || isBatchNaming) && (
                <div className="glass-panel rounded-2xl p-4 flex items-center gap-4 shrink-0 border border-primary/20">
                    <Loader2 className="w-5 h-5 text-primary animate-spin shrink-0" />
                    <div className="flex-1">
                        <div className="flex justify-between text-sm font-medium mb-1">
                            <span>{isBatchGenerating ? '批量生成章纲' : '批量生成章名'}</span>
                            <span className="text-primary">{isBatchGenerating ? `${batchProgress.current}/${batchProgress.total}` : `${namingProgress.current}/${namingProgress.total}`}</span>
                        </div>
                        <div className="w-full h-2 bg-muted rounded-full overflow-hidden">
                            <div
                                className="h-full bg-primary rounded-full transition-all duration-500"
                                style={{
                                    width: `${isBatchGenerating
                                        ? (batchProgress.total > 0 ? (batchProgress.current / batchProgress.total) * 100 : 0)
                                        : (namingProgress.total > 0 ? (namingProgress.current / namingProgress.total) * 100 : 0)
                                    }%`
                                }}
                            />
                        </div>
                    </div>
                </div>
            )}

            <div className="flex-1 flex space-x-6 min-h-0">
            {/* 左侧大纲树容器 */}
            <div className="w-80 h-full flex flex-col glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg">
                <div className="p-4 border-b border-border/50 bg-muted/20 flex justify-between items-center shrink-0">
                    <h3 className="font-semibold text-foreground flex items-center">
                        <FileText className="w-4 h-4 mr-2 text-primary" />
                        结构大纲
                    </h3>
                    <div className="flex space-x-1">
                        <button onClick={handleAddVolume} className="p-1.5 rounded-md hover:bg-muted text-muted-foreground transition-colors" title="添加新卷">
                            <Plus className="w-4 h-4" />
                        </button>
                    </div>
                </div>

                <div className="flex-1 overflow-y-auto p-3 space-y-1 no-scrollbar relative">
                    {loading ? (
                        <div className="absolute inset-0 flex items-center justify-center">
                            <Loader2 className="w-6 h-6 animate-spin text-muted-foreground" />
                        </div>
                    ) : outline.length > 0 ? (
                        renderTree(outline)
                    ) : (
                        <div className="pt-20 text-center text-muted-foreground text-sm">
                            <p>暂无大纲数据</p>
                            <button onClick={handleAddVolume} className="mt-4 text-primary hover:underline flex items-center justify-center mx-auto">
                                <Plus className="w-4 h-4 mr-1" /> 生成初始大纲
                            </button>
                        </div>
                    )}
                </div>
            </div>

            {/* 右侧节点编辑容器 */}
            <div className="flex-1 h-full glass-panel rounded-2xl overflow-hidden border border-border/50 shadow-lg flex flex-col items-center">
                {selectedNode ? (
                    <div className="w-full max-w-3xl flex-1 flex flex-col p-8 overflow-y-auto no-scrollbar">
                        <div className="flex flex-col sm:flex-row sm:items-center justify-between mb-8 pb-4 border-b border-border/30 gap-4">
                            <div className="flex items-center space-x-3 shrink-0">
                                <span className="px-3 py-1 bg-primary/10 text-primary text-[10px] font-bold rounded-full uppercase tracking-widest border border-primary/20">
                                    {selectedNode.level === 1 ? 'Volume 卷' : selectedNode.level === 2 ? 'Chapter 章' : 'Section 节'}
                                </span>
                            </div>

                            <div className="flex flex-wrap items-center gap-2 sm:justify-end">
                                {/* AI Action Group */}
                                {selectedNode.level === 1 && (
                                    <div className="flex items-center gap-2 mr-2 pr-2 border-r border-border/50">
                                        <button
                                            onClick={handleVolumeDeepen}
                                            disabled={isGeneratingAI || isBatchGenerating}
                                            className="h-9 flex items-center px-4 bg-purple-500/10 text-purple-500 border border-purple-500/20 rounded-xl hover:bg-purple-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0"
                                            title="AI 深化卷剧情，并自动提取名词入知识库"
                                        >
                                            <Sparkles className="w-3.5 h-3.5 mr-2 group-hover:scale-110 transition-transform" />
                                            {isGeneratingAI ? '深化中...' : <><span className="hidden xl:inline">深化</span>大纲<span className="hidden lg:inline ml-1 opacity-60 font-normal">(Tier 1)</span></>}
                                        </button>
                                        <button
                                            onClick={handleBatchGenerateChapters}
                                            disabled={isGeneratingAI || isBatchGenerating}
                                            className="relative overflow-hidden h-9 flex items-center px-4 bg-indigo-500/10 text-indigo-500 border border-indigo-500/20 rounded-xl hover:bg-indigo-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0"
                                            title="分批生成本卷下所有章节的简要大纲"
                                        >
                                            {isBatchGenerating && batchProgress.total > 0 && (
                                                <div
                                                    className="absolute left-0 top-0 bottom-0 bg-indigo-500/20 transition-all duration-300"
                                                    style={{ width: `${(batchProgress.current / batchProgress.total) * 100}%` }}
                                                />
                                            )}
                                            <div className="relative z-10 flex items-center">
                                                <Loader2 className={cn("w-3.5 h-3.5 mr-2", isBatchGenerating && "animate-spin")} />
                                                {isBatchGenerating ? `${batchProgress.current}/${batchProgress.total}` : <><span className="hidden xl:inline">批量</span>章纲<span className="hidden lg:inline ml-1 opacity-60 font-normal">(Tier 2)</span></>}
                                            </div>
                                        </button>
                                        <button
                                            onClick={handleBatchGenerateChapterTitles}
                                            disabled={isGeneratingAI || isBatchGenerating || isBatchNaming}
                                            className="relative overflow-hidden h-9 flex items-center px-4 bg-teal-500/10 text-teal-500 border border-teal-500/20 rounded-xl hover:bg-teal-500/20 transition-all text-xs font-bold disabled:opacity-50 group shrink-0"
                                            title="根据章纲摘要批量生成富有悬念感的章节名"
                                        >
                                            {isBatchNaming && namingProgress.total > 0 && (
                                                <div
                                                    className="absolute left-0 top-0 bottom-0 bg-teal-500/20 transition-all duration-300"
                                                    style={{ width: `${(namingProgress.current / namingProgress.total) * 100}%` }}
                                                />
                                            )}
                                            <div className="relative z-10 flex items-center">
                                                <FileText className={cn("w-3.5 h-3.5 mr-2", isBatchNaming && "animate-spin")} />
                                                {isBatchNaming ? `${namingProgress.current}/${namingProgress.total}` : <><span className="hidden xl:inline">批量</span>命名<span className="hidden lg:inline ml-1 opacity-60 font-normal">(2.5)</span></>}
                                            </div>
                                        </button>
                                    </div>
                                )}

                                {selectedNode.level === 1 && (
                                    <label className="flex items-center gap-1.5 text-[10px] text-muted-foreground cursor-pointer mr-2 shrink-0">
                                        <input
                                            type="checkbox"
                                            checked={skipExistingSummaries}
                                            onChange={e => setSkipExistingSummaries(e.target.checked)}
                                            className="rounded border-border text-primary focus:ring-primary/50 w-3 h-3"
                                        />
                                        跳过已有章纲
                                    </label>
                                )}
                                {/* Normal Action Group */}
                                {selectedNode.level === 2 && (
                                    <button
                                        onClick={() => { setPendingChapterId(selectedNode.id); setActivePanel('write'); }}
                                        className="h-9 flex items-center px-4 bg-muted hover:bg-muted/80 text-foreground/80 border border-border/50 rounded-xl transition-all text-xs font-bold shrink-0"
                                    >
                                        <FileEdit className="w-3.5 h-3.5 mr-2" />
                                        <span className="hidden sm:inline">前往创作</span>正文
                                    </button>
                                )}
                                
                                {selectedNode.level < 3 && (
                                    <button
                                        onClick={handleAddChildNode}
                                        className="h-9 flex items-center px-4 bg-muted hover:bg-muted/80 text-foreground/80 border border-border/50 rounded-xl transition-all text-xs font-bold shrink-0"
                                    >
                                        <Plus className="w-3.5 h-3.5 mr-2" />
                                        添加子节点
                                    </button>
                                )}

                                <button
                                    onClick={handleDeleteNode}
                                    className="h-9 flex items-center px-4 text-red-500/70 hover:text-red-500 hover:bg-red-500/5 rounded-xl transition-all text-xs font-bold"
                                >
                                    删除
                                </button>

                                <button
                                    onClick={handleSaveNode}
                                    disabled={saving}
                                    className="h-9 flex items-center px-6 bg-primary text-primary-foreground rounded-xl hover:shadow-lg hover:shadow-primary/20 transition-all text-sm font-bold disabled:opacity-50 active:scale-95"
                                >
                                    {saving ? <Loader2 className="w-4 h-4 mr-2 animate-spin" /> : <Save className="w-4 h-4 mr-2" />}
                                    保存
                                </button>
                            </div>
                        </div>

                        <div className="space-y-6">
                            <div className="space-y-2">
                                <label className="text-sm font-semibold text-foreground/80 flex items-center">
                                    <FileEdit className="w-4 h-4 mr-2" />
                                    节点标题
                                </label>
                                <input
                                    type="text"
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
                                <div className="relative group flex-1 min-h-[300px]">
                                    <textarea
                                        value={editedSummary}
                                        onChange={e => setEditedSummary(e.target.value)}
                                        className="w-full h-full min-h-[300px] bg-background border border-border/60 rounded-xl p-4 focus:outline-none focus:border-primary focus:ring-2 focus:ring-primary/20 transition-all resize-none leading-relaxed"
                                    />
                                    <button
                                        onClick={handleAIGenerateSummary}
                                        disabled={isGeneratingAI}
                                        className="absolute bottom-4 right-4 bg-primary/10 backdrop-blur-sm text-primary p-2 rounded-lg opacity-0 group-hover:opacity-100 transition-opacity hover:bg-primary/20 flex items-center disabled:opacity-100 disabled:cursor-not-allowed"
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
