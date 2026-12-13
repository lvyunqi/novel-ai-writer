import { useState, useRef, useEffect, useCallback, ChangeEvent } from 'react'
import { motion, AnimatePresence } from 'framer-motion'
import {
    Sparkles,
    Send,
    Bot,
    User,
    Loader2,
    RefreshCcw,
    ChevronDown,
    Lightbulb,
    Zap,
    BookOpen,
    UserPlus,
    Compass,
    Plus,
    History,
    Trash2,
    Edit2,
    ChevronLeft,
    ChevronRight,
    Terminal,
    Copy
} from 'lucide-react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { useAppStore } from '../store'
import { cn } from '../lib/utils'
import { showToast } from '../components/ui/ToastContainer'
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders'
import { isMobilePlatform } from '../lib/platform'
import ReactMarkdown from 'react-markdown'
import remarkGfm from 'remark-gfm'
import './Inspiration.css'

interface ChatMessage {
    role: 'user' | 'assistant' | 'system' | 'tool'
    content: string | null
    name?: string
    reasoning_content?: string
    tool_call_id?: string
    tool_calls?: any[]
    timestamp?: string
}

interface InspirationSession {
    id: string
    title: string
    messages: ChatMessage[]
    updated_at: string
}

const INSPIRATION_TEMPLATES = [
    { id: 'plot', label: '剧情推演', icon: Zap, prompt: '我正在写一部小说，目前剧情进展到：[在此输入环节]。请帮我推演后续三个可能的冲突转折点，要求既出人意料又合乎情理。' },
    { id: 'char', label: '人设完善', icon: UserPlus, prompt: '我需要设计一个具有[某种性格]特质的角色。请帮我构思他的三个核心矛盾点、一个独特的口头禅以及一个能瞬间立住人设的小动作。' },
    { id: 'world', label: '世界观补完', icon: Compass, prompt: '我的故事背景设定在[某种背景]。请帮我想出在这个世界观下，由于某种超自然/特殊规则导致的三个有趣的社会风俗或生活细节。' },
    { id: 'scene', label: '环境渲染', icon: BookOpen, prompt: '我需要描写一段[某种氛围]的场景。请用富有感染力的文字，从视觉、听觉、嗅觉三个维度提供一段约200字的描写范本。' },
]

const INSPIRATION_SYSTEM_PROMPT = `你是一个知识渊博、富有创造力的小说创作助手。你的任务是协助作者解决剧情、设定、人物和世界观等方面的问题。

为了提供最准确、最符合已有设定且具有深度的建议，你必须遵循以下准则：
1. **优先检索**：当你回答涉及特定人物、势力、地点或已发生的剧情时，请务必先使用 search_knowledge、get_outline 或 read_arc_summary 工具核实细节。
2. **深度推演**：在给出建议前，你可以先使用 think_out_loud 整理思路，分析当前需求的冲突点或潜在机会。
3. **保持一致**：所有灵感和建议必须建立在作品已有设定的平衡点上。
4. **工具自主性**：你可以根据需要多次调用不同工具。不要编造你不知道的设定。

你的目标是成为作者大脑的延伸，不仅提供答案，更要激发灵感。`;

export function Inspiration() {
    const isMobile = isMobilePlatform()
    const { projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, llmMaxTokens, setLlmModel } = useAppStore()
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint)
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint)
    const [sessions, setSessions] = useState<InspirationSession[]>([])
    const [currentSessionId, setCurrentSessionId] = useState<string | null>(null)
    const [messages, setMessages] = useState<ChatMessage[]>([])
    const [input, setInput] = useState('')
    const [isStreaming, setIsStreaming] = useState(false)
    const [availableModels, setAvailableModels] = useState<string[]>([])
    const [isFetchingModels, setIsFetchingModels] = useState(false)
    const [isSidebarOpen, setIsSidebarOpen] = useState(!isMobile)
    const [agentActions, setAgentActions] = useState<string[]>([])

    const messagesContainerRef = useRef<HTMLDivElement>(null)
    const streamContentRef = useRef('')
    const currentMessagesRef = useRef<ChatMessage[]>([])
    const textareaRef = useRef<HTMLTextAreaElement>(null)

    // textarea 自适应高度
    const autoResizeTextarea = useCallback(() => {
        const el = textareaRef.current
        if (!el) return
        el.style.height = 'auto'
        el.style.height = Math.min(el.scrollHeight, isMobile ? 112 : 144) + 'px'
    }, [isMobile])

    // 获取并载入会话
    const loadSessions = async () => {
        if (!projectPath) return
        try {
            const data = await invoke<InspirationSession[]>('load_inspiration_sessions', { projectPath })
            setSessions(data)
            if (data.length > 0 && !currentSessionId) {
                setCurrentSessionId(data[0].id)
                setMessages(data[0].messages)
            } else if (data.length === 0) {
                createNewSession()
            }
        } catch (err) {
            console.error('Failed to load sessions:', err)
        }
    }

    const saveAllSessions = async (updatedSessions: InspirationSession[]) => {
        if (!projectPath) return
        try {
            await invoke('save_inspiration_sessions', { projectPath, sessions: updatedSessions })
        } catch (err) {
            console.error('Failed to save sessions:', err)
        }
    }

    const createNewSession = () => {
        const newSession: InspirationSession = {
            id: crypto.randomUUID(),
            title: '新会话 ' + new Date().toLocaleString(),
            messages: [
                {
                    role: 'assistant',
                    content: '你好！我是你的灵感助手。无论是剧情卡壳、人设苍白还是世界观单薄，都可以告诉我。我们可以一起头脑风暴，挖掘无限可能性。',
                    timestamp: new Date().toLocaleTimeString()
                }
            ],
            updated_at: new Date().toISOString()
        }
        const updated = [newSession, ...sessions]
        setSessions(updated)
        setCurrentSessionId(newSession.id)
        setMessages(newSession.messages)
        saveAllSessions(updated)
    }

    const deleteSession = (id: string, e: React.MouseEvent) => {
        e.stopPropagation()
        const updated = sessions.filter(s => s.id !== id)
        setSessions(updated)
        if (currentSessionId === id) {
            if (updated.length > 0) {
                setCurrentSessionId(updated[0].id)
                setMessages(updated[0].messages)
            } else {
                createNewSession()
            }
        }
        saveAllSessions(updated)
    }

    const renameSession = (id: string, e: React.MouseEvent) => {
        e.stopPropagation()
        const session = sessions.find(s => s.id === id)
        if (!session) return
        const newTitle = window.prompt('请输入新的会话名称：', session.title)
        if (newTitle && newTitle.trim()) {
            const updated = sessions.map(s => s.id === id ? { ...s, title: newTitle.trim() } : s)
            setSessions(updated)
            saveAllSessions(updated)
        }
    }

    useEffect(() => {
        loadSessions()
    }, [projectPath])

    useEffect(() => {
        if (isMobile) {
            setIsSidebarOpen(false)
        }
    }, [isMobile])

    useEffect(() => {
        currentMessagesRef.current = messages
    }, [messages])

    const fetchModels = async () => {
        if (!fallbackEndpoint || !llmApiKey) return
        setIsFetchingModels(true)
        try {
            const res = await invoke<any>('fetch_models', { endpoint: fallbackEndpoint, apiKey: llmApiKey, proxyEnabled: llmProxyEnabled, proxyUrl: llmProxyUrl, llmDebugEnabled })
            if (res && res.models) {
                setAvailableModels(res.models)
                if (!llmModel && res.models.length > 0) {
                    setLlmModel(res.models[0])
                }
            }
        } catch (err) {
            console.error('Failed to fetch models:', err)
        } finally {
            setIsFetchingModels(false)
        }
    }

    useEffect(() => {
        fetchModels()
    }, [fallbackEndpoint, llmApiKey, llmProxyEnabled, llmProxyUrl])

    useEffect(() => {
        if (messagesContainerRef.current) {
            messagesContainerRef.current.scrollTop = messagesContainerRef.current.scrollHeight
        }
    }, [messages, isStreaming, agentActions])

    const handleSubmit = useCallback(async (customPrompt?: string) => {
        const text = customPrompt || input.trim()
        if (!text || isStreaming || !projectPath) return

        if (!customPrompt) setInput('')

        const userMsg: ChatMessage = {
            role: 'user',
            content: text,
            timestamp: new Date().toLocaleTimeString()
        }

        const newMessages = [...messages, userMsg]
        setMessages(newMessages)
        setIsStreaming(true)
        setAgentActions([])

        streamContentRef.current = ''
        const aiMsg: ChatMessage = {
            role: 'assistant',
            content: '',
            timestamp: new Date().toLocaleTimeString()
        }
        setMessages([...newMessages, aiMsg])

        // 监听 Token
        const unlistenToken = await listen<string>('chat-token', (event) => {
            if (typeof event.payload !== 'string') return;
            streamContentRef.current += event.payload
            const currentContent = streamContentRef.current
            setMessages(prev => {
                const last = prev[prev.length - 1]
                if (last && last.role === 'assistant') {
                    return [...prev.slice(0, -1), { ...last, content: currentContent }]
                }
                return prev
            })
        })

        // 监听 Agent 行动
        const unlistenAction = await listen<string>('agent-action', (event) => {
            setAgentActions(prev => [...prev, event.payload])
        })

        // 监听完成
        const unlistenDone = await listen<string>('chat-done', (event) => {
            if (typeof event.payload !== 'string') return;
            setIsStreaming(false)
        })

        try {
            const result = await invoke<any>('agent_chat', {
                projectPath,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                messages: [
                    { role: 'system', content: INSPIRATION_SYSTEM_PROMPT },
                    ...newMessages.map(m => {
                        const { timestamp, ...rest } = m;
                        return rest;
                    })
                ],
                temperature: 0.8,
                maxTokens: normalizeMaxTokens(llmMaxTokens)
            })

            if (result.success && result.data) {
                try {
                    const history = JSON.parse(result.data) as ChatMessage[];
                    // 补齐本地展示用的 timestamp，并过滤掉注入的 system prompt
                    const processed = history.map((m, idx) => ({
                        ...m,
                        timestamp: m.role === 'user' ? (newMessages[idx]?.timestamp || new Date().toLocaleTimeString()) :
                            (idx === history.length - 1 ? new Date().toLocaleTimeString() : '')
                    })).filter(m => m.role !== 'system');

                    setMessages(processed);

                    // 更新 Session
                    const updatedSessions = sessions.map(s =>
                        s.id === currentSessionId
                            ? { ...s, messages: processed, updated_at: new Date().toISOString() }
                            : s
                    );
                    setSessions(updatedSessions);
                    saveAllSessions(updatedSessions);
                } catch (e) {
                    console.error('Failed to parse history:', e);
                }
            }
        } catch (err) {
            console.error('Agent chat error:', err)
            setMessages(prev => [...prev, { role: 'system', content: `[错误]: ${err}`, timestamp: new Date().toLocaleTimeString() }])
        } finally {
            setIsStreaming(false)
            unlistenToken()
            unlistenAction()
            unlistenDone()
        }
    }, [input, isStreaming, messages, fallbackEndpoint, llmApiKey, llmModel, fallbackModel, llmProxyEnabled, llmProxyUrl, llmLongContextEnabled, llmMaxTokens, projectPath, sessions, currentSessionId])

    return (
        <div className={cn("h-full min-h-0 flex overflow-hidden", isMobile ? "flex-col gap-3" : "gap-4")}>
            {/* Sidebar: Session History */}
            {!isMobile && (
                <motion.div
                    initial={false}
                    animate={{ width: isSidebarOpen ? 260 : 0, opacity: isSidebarOpen ? 1 : 0 }}
                    className="flex flex-col gap-4 overflow-hidden"
                >
                    <div className="glass-panel rounded-2xl border-primary/10 shadow-lg flex flex-col h-full overflow-hidden">
                        <div className="p-4 border-b border-border/50 flex items-center justify-between shrink-0">
                            <div className="flex items-center gap-2">
                                <History className="w-4 h-4 text-primary" />
                                <span className="text-xs font-bold font-mono tracking-tighter uppercase">会话历史</span>
                            </div>
                            <button
                                onClick={createNewSession}
                                className="p-1.5 hover:bg-primary/10 text-primary rounded-lg transition-colors"
                                title="新建会话"
                            >
                                <Plus className="w-4 h-4" />
                            </button>
                        </div>

                        <div className="flex-1 overflow-y-auto p-2 space-y-1 scrollbar-hide">
                            {sessions.map(s => (
                                <div
                                    key={s.id}
                                    onClick={() => {
                                        setCurrentSessionId(s.id)
                                        setMessages(s.messages)
                                    }}
                                    className={cn(
                                        "group relative p-3 rounded-xl cursor-pointer transition-all border border-transparent",
                                        currentSessionId === s.id
                                            ? "bg-primary/10 border-primary/20 text-primary"
                                            : "hover:bg-muted/50 text-muted-foreground hover:text-foreground"
                                    )}
                                >
                                    <div className="text-xs font-medium truncate pr-16">{s.title}</div>
                                    <div className="text-[10px] opacity-50 mt-1 font-mono">{new Date(s.updated_at).toLocaleDateString()}</div>

                                    <div className="absolute right-2 top-1/2 -translate-y-1/2 flex items-center gap-1 opacity-0 group-hover:opacity-100 transition-opacity">
                                        <button
                                            onClick={(e) => renameSession(s.id, e)}
                                            className="p-1 hover:bg-primary/20 rounded text-primary"
                                        >
                                            <Edit2 className="w-3 h-3" />
                                        </button>
                                        <button
                                            onClick={(e) => deleteSession(s.id, e)}
                                            className="p-1 hover:bg-rose-500/20 rounded text-rose-500"
                                        >
                                            <Trash2 className="w-3 h-3" />
                                        </button>
                                    </div>
                                </div>
                            ))}
                        </div>
                    </div>
                </motion.div>
            )}

            {!isMobile && (
                <button
                    onClick={() => setIsSidebarOpen(!isSidebarOpen)}
                    className="self-center p-1 rounded-full hover:bg-muted transition-colors text-muted-foreground z-10"
                >
                    {isSidebarOpen ? <ChevronLeft className="w-4 h-4" /> : <ChevronRight className="w-4 h-4" />}
                </button>
            )}

            {/* Main Content */}
            <div className={cn("flex-1 min-h-0 flex flex-col overflow-hidden", isMobile ? "gap-3" : "space-y-4")}>
                {/* Header */}
                <div className={cn(
                    "glass-panel border-primary/10 shadow-lg flex-shrink-0",
                    isMobile ? "rounded-xl p-3" : "rounded-2xl p-4"
                )}>
                    <div className={cn("flex gap-3", isMobile ? "items-start justify-between" : "items-center justify-between")}>
                        <div className="flex min-w-0 items-center gap-3">
                            <div className={cn("bg-primary/10 rounded-lg shrink-0", isMobile ? "p-2" : "p-2")}>
                                <Lightbulb className="w-5 h-5 text-primary" />
                            </div>
                            <div className="min-w-0">
                                <h2 className={cn("font-bold truncate", isMobile ? "text-base" : "text-lg")}>灵感辅助</h2>
                                {!isMobile && <p className="text-[10px] text-muted-foreground uppercase tracking-widest">Inspiration Brainstorming Assistant</p>}
                                {isMobile && <p className="text-xs text-muted-foreground truncate">AI 对话 · 剧情与设定推演</p>}
                            </div>
                        </div>

                        <div className={cn("flex items-center gap-2", isMobile && "shrink-0")}>
                            {!isMobile && (
                                <div className="relative group">
                                    <select
                                        value={llmModel}
                                        onChange={(e) => setLlmModel(e.target.value)}
                                        className="appearance-none bg-muted/30 border border-border/50 rounded-lg px-4 py-1.5 pr-8 text-xs font-medium focus:outline-none focus:ring-1 focus:ring-primary/50 cursor-pointer min-w-[160px]"
                                    >
                                        {!llmModel && <option value="">选择模型...</option>}
                                        {availableModels.map(m => (
                                            <option key={m} value={m}>{m}</option>
                                        ))}
                                    </select>
                                    <ChevronDown className="absolute right-2 top-1/2 -translate-y-1/2 w-3.5 h-3.5 text-muted-foreground pointer-events-none" />
                                </div>
                            )}
                            <button
                                onClick={createNewSession}
                                className="p-2 rounded-lg hover:bg-primary/10 text-primary transition-colors"
                                title="新建会话"
                            >
                                <Plus className="w-4 h-4" />
                            </button>
                            <button
                                onClick={fetchModels}
                                disabled={isFetchingModels}
                                className="p-2 rounded-lg hover:bg-muted transition-colors text-muted-foreground"
                                title="刷新模型列表"
                            >
                                <RefreshCcw className={cn("w-4 h-4", isFetchingModels && "animate-spin")} />
                            </button>
                        </div>
                    </div>

                    {isMobile && (
                        <div className="relative group">
                            <select
                                value={llmModel}
                                onChange={(e) => setLlmModel(e.target.value)}
                                className="mt-3 w-full appearance-none bg-muted/30 border border-border/50 rounded-lg px-3 py-2 pr-8 text-xs font-medium focus:outline-none focus:ring-1 focus:ring-primary/50 cursor-pointer"
                            >
                                {!llmModel && <option value="">选择模型...</option>}
                                {availableModels.map(m => (
                                    <option key={m} value={m}>{m}</option>
                                ))}
                            </select>
                            <ChevronDown className="absolute right-2 bottom-2.5 w-3.5 h-3.5 text-muted-foreground pointer-events-none" />
                        </div>
                    )}
                </div>

                {isMobile && (
                    <div className="flex shrink-0 gap-2 overflow-x-auto no-scrollbar pb-0.5">
                        {INSPIRATION_TEMPLATES.map(tpl => (
                            <button
                                key={tpl.id}
                                onClick={() => handleSubmit(tpl.prompt)}
                                disabled={isStreaming}
                                className="flex min-w-[7.2rem] items-center gap-2 rounded-xl border border-border/50 bg-muted/10 px-3 py-2 text-left transition-colors disabled:opacity-50"
                            >
                                <tpl.icon className="h-4 w-4 shrink-0 text-primary/70" />
                                <span className="text-xs font-semibold">{tpl.label}</span>
                            </button>
                        ))}
                    </div>
                )}

                <div className={cn("flex-1 min-h-0 flex overflow-hidden", isMobile ? "gap-0" : "gap-4")}>
                    {/* Chat Window */}
                    <div className={cn(
                        "flex-1 glass-panel border-primary/5 shadow-xl flex flex-col overflow-hidden relative",
                        isMobile ? "rounded-xl" : "rounded-2xl"
                    )}>
                        <div ref={messagesContainerRef} className={cn("flex-1 overflow-y-auto space-y-6 scroll-smooth", isMobile ? "p-3" : "p-6")}>
                            <AnimatePresence initial={false}>
                                {messages.map((msg, i) => (
                                    <motion.div
                                        key={i}
                                        initial={{ opacity: 0, y: 10 }}
                                        animate={{ opacity: 1, y: 0 }}
                                        className={cn(
                                            "flex gap-4",
                                            isMobile ? "max-w-[96%]" : "max-w-[90%]",
                                            msg.role === 'user' ? "ml-auto flex-row-reverse" : "mr-auto"
                                        )}
                                    >
                                        <div className={cn(
                                            "w-8 h-8 rounded-full flex items-center justify-center shrink-0 shadow-sm transition-colors",
                                            msg.role === 'user' ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground"
                                        )}>
                                            {msg.role === 'user' ? <User className="w-4 h-4" /> : <Bot className="w-4 h-4" />}
                                        </div>
                                        <div className={cn(
                                            "space-y-1",
                                            msg.role === 'user' ? "items-end" : "items-start"
                                        )}>
                                            <div className={cn(
                                                "rounded-2xl text-sm leading-loose",
                                                isMobile ? "px-3 py-2" : "px-4 py-2.5",
                                                msg.role === 'user'
                                                    ? "bg-primary text-primary-foreground rounded-tr-sm shadow-md"
                                                    : "bg-muted/40 text-foreground/90 border border-border/50 rounded-tl-sm"
                                            )}>
                                                {msg.role === 'assistant' ? (
                                                    <div className="markdown-content">
                                                        <ReactMarkdown remarkPlugins={[remarkGfm]}>
                                                            {(msg.content || (isStreaming && i === messages.length - 1 ? '▌' : '')) as string}
                                                        </ReactMarkdown>
                                                    </div>
                                                ) : (
                                                    <div className="whitespace-pre-wrap">
                                                        {msg.content}
                                                    </div>
                                                )}
                                            </div>
                                            <div className="flex items-center gap-2 px-2">
                                                {msg.timestamp && (
                                                    <span className="text-[10px] text-muted-foreground/50 font-mono">
                                                        {msg.timestamp}
                                                    </span>
                                                )}
                                                {msg.role === 'assistant' && msg.content && (
                                                    <button
                                                        onClick={() => {
                                                            navigator.clipboard.writeText(msg.content || '')
                                                            showToast('已复制到剪贴板', 'success')
                                                        }}
                                                        className="text-muted-foreground/40 hover:text-muted-foreground transition-colors"
                                                        title="复制全文"
                                                    >
                                                        <Copy className="w-3 h-3" />
                                                    </button>
                                                )}
                                            </div>
                                        </div>
                                    </motion.div>
                                ))}
                            </AnimatePresence>

                            {/* Agent Thinking Activity Log */}
                            {agentActions.length > 0 && (
                                <motion.div
                                    initial={{ opacity: 0, height: 0 }}
                                    animate={{ opacity: 1, height: 'auto' }}
                                    className="pt-4"
                                >
                                    <div className="bg-muted/20 border border-primary/10 rounded-xl p-4 space-y-2">
                                        <div className="flex items-center gap-2 text-primary border-b border-primary/10 pb-2 mb-2">
                                            <Terminal className="w-3.5 h-3.5" />
                                            <span className="text-[10px] font-bold uppercase tracking-wider">AI 思考活动 & 工具调用日志</span>
                                        </div>
                                        {agentActions.map((action, idx) => (
                                            <motion.div
                                                key={idx}
                                                initial={{ opacity: 0, x: -5 }}
                                                animate={{ opacity: 1, x: 0 }}
                                                className="text-[10px] font-mono text-muted-foreground flex gap-2"
                                            >
                                                <span className="text-primary italic">[{idx + 1}]</span>
                                                <span>{action}</span>
                                            </motion.div>
                                        ))}
                                        {isStreaming && (
                                            <div className="flex items-center gap-1.5 pt-1">
                                                <Loader2 className="w-3 h-3 text-primary animate-spin" />
                                                <span className="text-[10px] text-primary/70 animate-pulse">Agent 正在执行任务...</span>
                                            </div>
                                        )}
                                    </div>
                                </motion.div>
                            )}
                        </div>

                        {/* Input Area */}
                        <div className={cn("border-t border-border/50 bg-background/50 backdrop-blur-md", isMobile ? "p-3" : "p-4")}>
                            <form
                                onSubmit={(e) => { e.preventDefault(); handleSubmit() }}
                                className="relative flex items-end gap-2"
                            >
                                <div className="relative flex-1">
                                    <textarea
                                        ref={textareaRef}
                                        value={input}
                                        onChange={(e: ChangeEvent<HTMLTextAreaElement>) => {
                                            setInput(e.target.value)
                                            autoResizeTextarea()
                                        }}
                                        placeholder={isStreaming ? "灵感流淌中..." : "在此输入你的想法，或者点击右侧模板..."}
                                        rows={1}
                                        disabled={isStreaming}
                                        onKeyDown={(e) => {
                                            if (e.key === 'Enter' && !e.shiftKey) {
                                                e.preventDefault()
                                                handleSubmit()
                                            }
                                        }}
                                        className={cn(
                                            "w-full bg-muted/30 border border-border/50 rounded-xl pl-4 pr-12 focus:outline-none focus:ring-1 focus:ring-primary/40 text-sm resize-none transition-all scrollbar-hide",
                                            isMobile ? "min-h-[44px] max-h-28 py-2.5" : "min-h-[48px] max-h-36 py-3"
                                        )}
                                    />
                                    <button
                                        type="submit"
                                        disabled={!input.trim() || isStreaming}
                                        className="absolute right-2 bottom-2 p-2 bg-primary text-primary-foreground rounded-lg transition-all disabled:opacity-30 hover:shadow-lg hover:shadow-primary/20 hover:-translate-y-0.5"
                                    >
                                        {isStreaming ? <Loader2 className="w-4 h-4 animate-spin" /> : <Send className="w-4 h-4" />}
                                    </button>
                                </div>
                            </form>
                        </div>
                    </div>

                    {/* Right: Templates */}
                    {!isMobile && <div className="w-64 flex flex-col gap-3 shrink-0">
                        <div className="text-[10px] font-bold text-muted-foreground tracking-widest px-1 uppercase">灵感快捷模板</div>
                        {INSPIRATION_TEMPLATES.map(tpl => (
                            <button
                                key={tpl.id}
                                onClick={() => handleSubmit(tpl.prompt)}
                                disabled={isStreaming}
                                className="bg-muted/10 border border-border/50 hover:border-primary/30 p-4 rounded-xl text-left transition-all hover:bg-primary/5 group disabled:opacity-50"
                            >
                                <tpl.icon className="w-4 h-4 text-primary/60 mb-2 group-hover:scale-110 transition-transform" />
                                <div className="text-xs font-bold mb-1">{tpl.label}</div>
                                <div className="text-[10px] text-muted-foreground line-clamp-2 leading-relaxed">点击直接发送模板</div>
                            </button>
                        ))}

                        <div className="mt-auto bg-amber-500/5 border border-amber-500/10 p-4 rounded-xl">
                            <div className="flex items-center gap-2 text-amber-500 mb-1">
                                <Sparkles className="w-3.5 h-3.5" />
                                <span className="text-[10px] font-bold uppercase">灵感说明</span>
                            </div>
                            <p className="text-[10px] text-muted-foreground leading-relaxed italic">
                                助手已获取项目查询权限，它在建议时会参考你的已有章节、大纲及知识库设定。
                            </p>
                        </div>
                    </div>}
                </div>
            </div>
        </div>
    )
}
