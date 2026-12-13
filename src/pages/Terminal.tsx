import React, { useState, useRef, useEffect, useCallback } from 'react';
import { motion } from 'framer-motion';
import { Terminal as TerminalIcon, Sparkles, Loader2 } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { useAppStore } from '../store';
import { getFallbackEndpoint, getFallbackModel, normalizeMaxTokens } from '../lib/llmProviders';

interface ChatMessage {
    id: string;
    role: 'user' | 'assistant' | 'system';
    content: string;
    timestamp: string;
}

/**
 * AI 控制台 — SSE 流式对话模式
 * 通过 Rust chat_stream 命令调用 OpenAI 兼容接口，
 * 前端监听 Tauri 事件 "chat-token" / "chat-done" 实现逐字输出
 */
export function Terminal() {
    const [messages, setMessages] = useState<ChatMessage[]>([
        {
            id: 'msg-system-1',
            role: 'system',
            content: '欢迎进入 AI Novel Writer 极客工作台！\n输入 /help 查看所有指令，或直接使用自然语言与 AI 对话。\n\n请先在「偏好设置」页面配置好 API Endpoint、Key 和模型。',
            timestamp: new Date().toLocaleTimeString()
        }
    ]);
    const { projectPath, llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, llmApiProtocol, llmMaxTokens } = useAppStore();
    const fallbackEndpoint = getFallbackEndpoint(llmProvider, llmEndpoint);
    const fallbackModel = getFallbackModel(llmProvider, llmEndpoint);
    const [input, setInput] = useState('');
    const [isStreaming, setIsStreaming] = useState(false);
    const messagesContainerRef = useRef<HTMLDivElement>(null);
    const streamContentRef = useRef('');
    const streamMsgIdRef = useRef('');

    // 始终滚动到最新消息
    useEffect(() => {
        if (messagesContainerRef.current) {
            messagesContainerRef.current.scrollTop = messagesContainerRef.current.scrollHeight;
        }
    }, [messages, isStreaming]);

    /**
     * 处理 /help 等本地命令
     */
    const handleLocalCommand = (cmd: string): string | null => {
        const trimmed = cmd.trim().toLowerCase();
        if (trimmed === '/help') {
            return `可用命令:
  /help          — 显示此帮助信息
  /status        — 查看当前项目状态
  /write <提示>  — 直接让 AI 生成章节内容
  /review <内容> — 审查已有文本

也可以直接输入自然语言与 AI 对话。`;
        }
        if (trimmed === '/status') {
            return `当前状态: 就绪\n已配置模型: (请在偏好设置中查看)`;
        }
        return null; // 非本地命令
    };

    /**
     * 流式对话提交
     */
    const handleSubmit = useCallback(async (e: React.FormEvent) => {
        e.preventDefault();
        if (!input.trim() || isStreaming) return;

        const userContent = input.trim();
        const userMsg: ChatMessage = {
            id: `msg-${Date.now()}`,
            role: 'user',
            content: userContent,
            timestamp: new Date().toLocaleTimeString()
        };

        setMessages(prev => [...prev, userMsg]);
        setInput('');

        // 检查是否是本地命令
        const localResponse = handleLocalCommand(userContent);
        if (localResponse) {
            const sysMsg: ChatMessage = {
                id: `msg-sys-${Date.now()}`,
                role: 'system',
                content: localResponse,
                timestamp: new Date().toLocaleTimeString()
            };
            setMessages(prev => [...prev, sysMsg]);
            return;
        }

        // 开始流式 AI 对话
        setIsStreaming(true);

        const aiMsgId = `msg-ai-${Date.now()}`;
        streamMsgIdRef.current = aiMsgId;
        streamContentRef.current = '';

        // 先插入一个空的 AI 消息占位
        const aiPlaceholder: ChatMessage = {
            id: aiMsgId,
            role: 'assistant',
            content: '',
            timestamp: new Date().toLocaleTimeString()
        };
        setMessages(prev => [...prev, aiPlaceholder]);

        // 监听流式 token 事件
        const unlistenToken = await listen<string>('chat-token', (event) => {
            if (typeof event.payload !== 'string') return;
            streamContentRef.current += event.payload;
            const currentContent = streamContentRef.current;
            const currentId = streamMsgIdRef.current;
            setMessages(prev =>
                prev.map(m => m.id === currentId ? { ...m, content: currentContent } : m)
            );
        });

        // 监听完成事件
        const unlistenDone = await listen<string>('chat-done', (event) => {
            if (typeof event.payload !== 'string') return;
            setIsStreaming(false);
            unlistenToken();
            unlistenDone();
        });

        // 构建对话历史（最近 10 条非 system 消息）
        const chatHistory = [...messages, userMsg]
            .filter(m => m.role !== 'system')
            .slice(-10)
            .map(m => ({ role: m.role, content: m.content }));

        try {
            // 调用 Rust chat_stream 命令 — 它会通过事件推送 token
            // 从 Zustand store 中读取用户保存的配置
            await invoke('chat_stream', {
                projectPath,
                endpoint: fallbackEndpoint,
                apiKey: llmApiKey,
                model: llmModel || fallbackModel,
                proxyEnabled: llmProxyEnabled,
                proxyUrl: llmProxyUrl,
                llmDebugEnabled,
                llmLongContextEnabled,
                llmApiProtocol,
                messages: chatHistory,
                temperature: 0.7,
                maxTokens: normalizeMaxTokens(llmMaxTokens),
            });
        } catch (error) {
            // 如果 invoke 本身就抛异常
            streamContentRef.current += `\n\n[错误: ${error}]`;
            const finalContent = streamContentRef.current;
            const finalId = streamMsgIdRef.current;
            setMessages(prev =>
                prev.map(m => m.id === finalId ? { ...m, content: finalContent } : m)
            );
            setIsStreaming(false);
            unlistenToken();
            unlistenDone();
        }
    }, [input, isStreaming, messages, projectPath, fallbackEndpoint, llmApiKey, llmModel, fallbackModel, llmProxyEnabled, llmProxyUrl, llmLongContextEnabled, llmApiProtocol, llmMaxTokens]);

    return (
        <div className="h-full w-full flex flex-col pt-0">
            <div className="flex items-center mb-4 text-muted-foreground">
                <TerminalIcon className="w-5 h-5 mr-2 text-primary" />
                <h2 className="text-xl font-bold font-mono tracking-wider">AI Console Mode</h2>
                {isStreaming && (
                    <span className="ml-3 flex items-center text-xs text-primary animate-pulse">
                        <Loader2 className="w-3 h-3 mr-1 animate-spin" />
                        流式生成中...
                    </span>
                )}
            </div>

            <div className="flex-1 glass-panel rounded-2xl overflow-hidden flex flex-col border-primary/10 shadow-xl shadow-primary/5">
                {/* 仿终端标题栏 */}
                <div className="h-10 bg-black/5 dark:bg-white/5 border-b border-white/10 flex items-center px-4 space-x-2">
                    <div className="w-3 h-3 rounded-full bg-red-400/80"></div>
                    <div className="w-3 h-3 rounded-full bg-yellow-400/80"></div>
                    <div className="w-3 h-3 rounded-full bg-green-400/80"></div>
                    <span className="ml-4 text-xs font-mono opacity-50">tty-novel-agent · SSE Stream</span>
                </div>

                {/* 消息区域 */}
                <div ref={messagesContainerRef} className="flex-1 overflow-y-auto p-6 space-y-6">
                    {messages.map((msg) => (
                        <motion.div
                            key={msg.id}
                            initial={{ opacity: 0, y: 10 }}
                            animate={{ opacity: 1, y: 0 }}
                            className={`flex flex-col max-w-[85%] ${msg.role === 'user' ? 'ml-auto items-end' : 'mr-auto items-start'}`}
                        >
                            <div className="text-xs text-muted-foreground/60 mb-1 px-1">{msg.role === 'user' ? 'You' : msg.role === 'system' ? 'System' : 'Agent'} · {msg.timestamp}</div>
                            <div className={`
                p-4 rounded-2xl 
                ${msg.role === 'system' ? 'bg-primary/5 border border-primary/20 text-foreground text-sm font-mono whitespace-pre-wrap rounded-tl-sm w-full' : ''}
                ${msg.role === 'assistant' ? 'bg-background glass-panel rounded-tl-sm prose dark:prose-invert max-w-none text-sm leading-relaxed whitespace-pre-wrap' : ''}
                ${msg.role === 'user' ? 'bg-primary text-primary-foreground rounded-tr-sm text-sm whitespace-pre-wrap' : ''}
              `}>
                                {msg.content || (isStreaming && msg.id === streamMsgIdRef.current ? '▌' : '')}
                            </div>
                        </motion.div>
                    ))}

                    {isStreaming && messages[messages.length - 1]?.role !== 'assistant' && (
                        <motion.div
                            initial={{ opacity: 0 }}
                            animate={{ opacity: 1 }}
                            className="mr-auto"
                        >
                            <div className="flex space-x-2 p-4 bg-background glass-panel rounded-2xl rounded-tl-sm">
                                <div className="w-2 h-2 rounded-full bg-primary/40 animate-bounce" style={{ animationDelay: '0ms' }} />
                                <div className="w-2 h-2 rounded-full bg-primary/60 animate-bounce" style={{ animationDelay: '150ms' }} />
                                <div className="w-2 h-2 rounded-full bg-primary/80 animate-bounce" style={{ animationDelay: '300ms' }} />
                            </div>
                        </motion.div>
                    )}
                </div>

                {/* 输入区域 */}
                <div className="p-4 border-t border-border/50 bg-background/50 backdrop-blur-md">
                    <form onSubmit={handleSubmit} className="relative">
                        <input
                            type="text"
                            value={input}
                            onChange={(e) => setInput(e.target.value)}
                            placeholder={isStreaming ? '正在生成中，请稍候...' : '输入你的指令，例如 /help 或直接对话...'}
                            disabled={isStreaming}
                            className="w-full bg-background border border-border rounded-xl pl-4 pr-12 py-3 focus:outline-none focus:ring-2 focus:ring-primary/50 shadow-sm font-mono text-sm disabled:opacity-60"
                            autoFocus
                        />
                        <button
                            type="submit"
                            disabled={!input.trim() || isStreaming}
                            className="absolute right-2 top-1/2 -translate-y-1/2 p-1.5 bg-primary/10 text-primary hover:bg-primary/20 rounded-lg transition-colors disabled:opacity-50"
                        >
                            {input.startsWith('/') ? <TerminalIcon className="w-4 h-4" /> : <Sparkles className="w-4 h-4" />}
                        </button>
                    </form>
                </div>
            </div>
        </div>
    );
}
