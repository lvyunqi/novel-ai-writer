import { useState, useEffect, useRef, useCallback } from 'react';
import { fetchModels } from '../lib/api';
import { RefreshCw, Moon, Sun, CheckCircle2, Eye, EyeOff, Wifi, WifiOff, Loader2, Bug, Trash2, Copy, Maximize2, ShieldCheck } from 'lucide-react';
import { useAppStore, type LlmProviderConfig, type LlmProviderConfigMap } from '../store';
import { cn } from '../lib/utils';
import { showToast } from '../components/ui/ToastContainer';
import { getLongContextModel, getProviderPreset, LLM_API_PROTOCOL_OPTIONS, LLM_PROVIDER_PRESETS, LLM_MAX_TOKENS_MIN, normalizeMaxTokens, prefersLongContextModel, type LlmApiProtocol, type LlmProvider } from '../lib/llmProviders';

const getDefaultProviderConfig = (provider: LlmProvider): LlmProviderConfig => {
    const preset = getProviderPreset(provider);
    return {
        endpoint: preset.endpoint,
        apiKey: '',
        model: preset.defaultModel,
    };
};

const normalizeProviderConfig = (provider: LlmProvider, config?: Partial<LlmProviderConfig> | null): LlmProviderConfig => {
    const defaults = getDefaultProviderConfig(provider);
    return {
        endpoint: config?.endpoint?.trim() ? config.endpoint : defaults.endpoint,
        apiKey: config?.apiKey ?? defaults.apiKey,
        model: config?.model?.trim() ? config.model : defaults.model,
    };
};

const hasMeaningfulProviderConfig = (provider: LlmProvider, config?: Partial<LlmProviderConfig> | null): boolean => {
    if (!config) return false;
    const defaults = getDefaultProviderConfig(provider);
    return Boolean(
        config.apiKey?.trim()
        || (config.endpoint?.trim() && config.endpoint.trim() !== defaults.endpoint)
        || (config.model?.trim() && config.model.trim() !== defaults.model)
    );
};

const resolveProviderConfig = (
    provider: LlmProvider,
    configs: LlmProviderConfigMap | undefined,
    activeProvider: LlmProvider,
    legacyActiveConfig: LlmProviderConfig,
): LlmProviderConfig => {
    const storedConfig = configs?.[provider];
    if (
        provider === activeProvider
        && hasMeaningfulProviderConfig(provider, legacyActiveConfig)
        && !hasMeaningfulProviderConfig(provider, storedConfig)
    ) {
        return normalizeProviderConfig(provider, legacyActiveConfig);
    }
    return normalizeProviderConfig(provider, storedConfig);
};

/**
 * 设置与偏好页面
 * LLM 配置实时自动保存到 Zustand persist
 */
export function Settings() {
    const {
        isDarkMode, setDarkMode,
        themeColor, setThemeColor,
        llmProvider, setLlmProvider,
        llmEndpoint, setLlmEndpoint,
        llmApiKey, setLlmApiKey,
        llmModel, setLlmModel,
        llmProviderConfigs, setLlmProviderConfig,
        llmProxyEnabled, setLlmProxyEnabled,
        llmProxyUrl, setLlmProxyUrl,
        llmDebugEnabled, setLlmDebugEnabled,
        llmLongContextEnabled, setLlmLongContextEnabled,
        llmApiProtocol, setLlmApiProtocol,
        llmMaxTokens, setLlmMaxTokens,
        llmDebugLogs, clearLlmDebugLogs,
        qualityRuleConfig, setQualityRuleConfig,
    } = useAppStore();

    // 本地编辑态
    const [provider, setProvider] = useState<LlmProvider>(llmProvider);
    const initialProviderConfig = resolveProviderConfig(
        llmProvider,
        llmProviderConfigs,
        llmProvider,
        { endpoint: llmEndpoint, apiKey: llmApiKey, model: llmModel },
    );
    const [endpoint, setEndpoint] = useState(initialProviderConfig.endpoint);
    const [apiKey, setApiKey] = useState(initialProviderConfig.apiKey);
    const [selectedModel, setSelectedModel] = useState(initialProviderConfig.model);
    const [proxyEnabled, setProxyEnabled] = useState(llmProxyEnabled);
    const [proxyUrl, setProxyUrl] = useState(llmProxyUrl);
    const [debugEnabled, setDebugEnabled] = useState(llmDebugEnabled);
    const [longContextEnabled, setLongContextEnabled] = useState(llmLongContextEnabled);
    const [apiProtocol, setApiProtocol] = useState<LlmApiProtocol>(llmApiProtocol);
    const [maxTokens, setMaxTokens] = useState(String(normalizeMaxTokens(llmMaxTokens)));
    const [aiFlavorCheckEnabled, setAiFlavorCheckEnabled] = useState(qualityRuleConfig.aiFlavorCheckEnabled);
    const [aiFlavorTerms, setAiFlavorTerms] = useState(qualityRuleConfig.aiFlavorTerms);
    const [forbiddenTerms, setForbiddenTerms] = useState(qualityRuleConfig.forbiddenTerms);
    const [blockedRuleCodes, setBlockedRuleCodes] = useState(qualityRuleConfig.blockedRuleCodes);
    const [warningRuleCodes, setWarningRuleCodes] = useState(qualityRuleConfig.warningRuleCodes);
    const [minTargetRatio, setMinTargetRatio] = useState(String(Math.round(qualityRuleConfig.minTargetRatio * 100)));
    const [shortOutputBlockChars, setShortOutputBlockChars] = useState(String(qualityRuleConfig.shortOutputBlockChars));
    const [shortOutputWarnChars, setShortOutputWarnChars] = useState(String(qualityRuleConfig.shortOutputWarnChars));
    const [loading, setLoading] = useState(false);
    const [models, setModels] = useState<string[]>([]);
    const [showKey, setShowKey] = useState(false);

    // 连通性测试
    const [testStatus, setTestStatus] = useState<'idle' | 'testing' | 'success' | 'fail'>('idle');

    // 自动保存计时器
    const autoSaveRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const [autoSaved, setAutoSaved] = useState(false);

    // 当 store 变化时同步
    useEffect(() => {
        const activeConfig = resolveProviderConfig(
            llmProvider,
            llmProviderConfigs,
            llmProvider,
            { endpoint: llmEndpoint, apiKey: llmApiKey, model: llmModel },
        );
        setProvider(llmProvider);
        setEndpoint(activeConfig.endpoint);
        setApiKey(activeConfig.apiKey);
        setSelectedModel(activeConfig.model);
        setProxyEnabled(llmProxyEnabled);
        setProxyUrl(llmProxyUrl);
        setDebugEnabled(llmDebugEnabled);
        setLongContextEnabled(llmLongContextEnabled);
        setApiProtocol(llmApiProtocol);
        setMaxTokens(String(normalizeMaxTokens(llmMaxTokens)));
        setAiFlavorCheckEnabled(qualityRuleConfig.aiFlavorCheckEnabled);
        setAiFlavorTerms(qualityRuleConfig.aiFlavorTerms);
        setForbiddenTerms(qualityRuleConfig.forbiddenTerms);
        setBlockedRuleCodes(qualityRuleConfig.blockedRuleCodes);
        setWarningRuleCodes(qualityRuleConfig.warningRuleCodes);
        setMinTargetRatio(String(Math.round(qualityRuleConfig.minTargetRatio * 100)));
        setShortOutputBlockChars(String(qualityRuleConfig.shortOutputBlockChars));
        setShortOutputWarnChars(String(qualityRuleConfig.shortOutputWarnChars));
    }, [llmProvider, llmEndpoint, llmApiKey, llmModel, llmProviderConfigs, llmProxyEnabled, llmProxyUrl, llmDebugEnabled, llmLongContextEnabled, llmApiProtocol, llmMaxTokens, qualityRuleConfig]);

    // 自动保存：每次本地编辑态变化后 1.5 秒自动同步到 store
    const scheduleAutoSave = useCallback(() => {
        if (autoSaveRef.current) clearTimeout(autoSaveRef.current);
        autoSaveRef.current = setTimeout(() => {
            setLlmProvider(provider);
            setLlmEndpoint(endpoint);
            setLlmApiKey(apiKey);
            setLlmModel(selectedModel);
            setLlmProviderConfig(provider, { endpoint, apiKey, model: selectedModel });
            setLlmProxyEnabled(proxyEnabled);
            setLlmProxyUrl(proxyUrl);
            setLlmDebugEnabled(debugEnabled);
            setLlmLongContextEnabled(longContextEnabled);
            setLlmApiProtocol(apiProtocol);
            setLlmMaxTokens(normalizeMaxTokens(maxTokens));
            setQualityRuleConfig({
                aiFlavorCheckEnabled,
                aiFlavorTerms,
                forbiddenTerms,
                blockedRuleCodes,
                warningRuleCodes,
                minTargetRatio: Math.min(1, Math.max(0.1, Number(minTargetRatio) / 100 || 0.65)),
                shortOutputBlockChars: Math.max(0, Number(shortOutputBlockChars) || 200),
                shortOutputWarnChars: Math.max(0, Number(shortOutputWarnChars) || 600),
            });
            setAutoSaved(true);
            setTimeout(() => setAutoSaved(false), 2500);
        }, 1500);
    }, [provider, endpoint, apiKey, selectedModel, proxyEnabled, proxyUrl, debugEnabled, longContextEnabled, apiProtocol, maxTokens, aiFlavorCheckEnabled, aiFlavorTerms, forbiddenTerms, blockedRuleCodes, warningRuleCodes, minTargetRatio, shortOutputBlockChars, shortOutputWarnChars, setLlmProvider, setLlmEndpoint, setLlmApiKey, setLlmModel, setLlmProviderConfig, setLlmProxyEnabled, setLlmProxyUrl, setLlmDebugEnabled, setLlmLongContextEnabled, setLlmApiProtocol, setLlmMaxTokens, setQualityRuleConfig]);

    useEffect(() => {
        scheduleAutoSave();
        return () => { if (autoSaveRef.current) clearTimeout(autoSaveRef.current); };
    }, [provider, endpoint, apiKey, selectedModel, proxyEnabled, proxyUrl, debugEnabled, longContextEnabled, apiProtocol, maxTokens, aiFlavorCheckEnabled, aiFlavorTerms, forbiddenTerms, blockedRuleCodes, warningRuleCodes, minTargetRatio, shortOutputBlockChars, shortOutputWarnChars, scheduleAutoSave]);

    const handleProviderChange = (nextProvider: LlmProvider) => {
        if (nextProvider === provider) return;
        if (autoSaveRef.current) {
            clearTimeout(autoSaveRef.current);
            autoSaveRef.current = null;
        }

        const currentConfig = { endpoint, apiKey, model: selectedModel };
        const nextConfigs = {
            ...(llmProviderConfigs ?? {}),
            [provider]: currentConfig,
        };
        const nextConfig = resolveProviderConfig(
            nextProvider,
            nextConfigs,
            llmProvider,
            { endpoint: llmEndpoint, apiKey: llmApiKey, model: llmModel },
        );

        setLlmProviderConfig(provider, currentConfig);
        setLlmProviderConfig(nextProvider, nextConfig);
        setLlmProvider(nextProvider);
        setLlmEndpoint(nextConfig.endpoint);
        setLlmApiKey(nextConfig.apiKey);
        setLlmModel(nextConfig.model);
        setProvider(nextProvider);
        setEndpoint(nextConfig.endpoint);
        setApiKey(nextConfig.apiKey);
        setSelectedModel(nextConfig.model);
        setModels([]);
        setTestStatus('idle');
    };

    const themes = [
        { id: 'blue', label: '默认蓝', colorClass: 'bg-blue-500' },
        { id: 'purple', label: '神秘紫', colorClass: 'bg-purple-500' },
        { id: 'green', label: '护眼绿', colorClass: 'bg-green-500' },
        { id: 'rose', label: '玫瑰红', colorClass: 'bg-rose-500' },
        { id: 'amber', label: '琥珀黄', colorClass: 'bg-amber-500' },
    ] as const;

    const recommendedLongContextModel = getLongContextModel(provider, endpoint);
    const currentModelSupportsLongContext = prefersLongContextModel(provider, endpoint, selectedModel);

    const handleFetchModels = async () => {
        if (!endpoint || !apiKey) {
            showToast('请先填写 Endpoint 和 API Key', 'warning');
            return;
        }
        setLoading(true);

        const result = await fetchModels(endpoint, apiKey, proxyEnabled, proxyUrl, debugEnabled);
        if (result.success) {
            setModels(result.models);
            showToast(`成功获取 ${result.models.length} 个模型`, 'success');
            if (result.models.length > 0 && !selectedModel) {
                setSelectedModel(result.models[0]);
            }
        } else {
            showToast(`获取模型失败: ${result.error}`, 'error');
        }
        setLoading(false);
    };

    const handleTestConnection = async () => {
        if (!endpoint || !apiKey) {
            showToast('请先填写 Endpoint 和 API Key', 'warning');
            return;
        }
        setTestStatus('testing');
        try {
            const result = await fetchModels(endpoint, apiKey, proxyEnabled, proxyUrl, debugEnabled);
            if (result.success) {
                setTestStatus('success');
                showToast('连接成功，API 可用', 'success');
            } else {
                setTestStatus('fail');
                showToast(`连接失败: ${result.error}`, 'error');
            }
        } catch {
            setTestStatus('fail');
            showToast('连接异常', 'error');
        }
        setTimeout(() => setTestStatus('idle'), 5000);
    };

    const formatDebugJson = (value: unknown) => {
        if (value === undefined || value === null) return '';
        const text = JSON.stringify(value, null, 2);
        return text.length > 20000 ? `${text.slice(0, 20000)}\n\n...已截断显示，复制日志可获取当前内存中的完整对象。` : text;
    };

    const handleCopyLog = async (log: unknown) => {
        await navigator.clipboard.writeText(JSON.stringify(log, null, 2));
        showToast('已复制调试日志', 'success');
    };

    return (
        <div className="max-w-4xl mx-auto py-8">
            <div className="flex items-center justify-between mb-8">
                <h2 className="text-3xl font-bold">偏好设置</h2>
                {autoSaved && (
                    <span className="flex items-center text-sm text-green-500 font-medium animate-in fade-in">
                        <CheckCircle2 className="w-4 h-4 mr-1.5" />
                        配置已自动保存
                    </span>
                )}
            </div>

            <div className="glass-panel p-8 rounded-2xl relative overflow-hidden">
                <div className="absolute -top-24 -right-24 w-64 h-64 bg-primary/5 rounded-full blur-[80px] pointer-events-none" />

                <h3 className="text-xl font-semibold mb-6 flex items-center">
                    LLM 服务配置
                    <span className="ml-3 text-xs text-muted-foreground font-normal">
                        修改后自动保存，重启后自动恢复
                    </span>
                </h3>

                <div className="space-y-6 relative z-10">
                    <div className="space-y-3">
                        <label className="text-sm font-medium text-muted-foreground">供应商协议</label>
                        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
                            {Object.values(LLM_PROVIDER_PRESETS).map((preset) => (
                                <button
                                    key={preset.id}
                                    onClick={() => handleProviderChange(preset.id)}
                                    className={cn(
                                        "text-left rounded-xl border px-4 py-3 transition-colors",
                                        provider === preset.id
                                            ? "border-primary bg-primary/10 text-foreground"
                                            : "border-border/50 bg-background/40 hover:border-primary/40"
                                    )}
                                >
                                    <div className="font-medium text-sm">{preset.label}</div>
                                    <div className="text-xs text-muted-foreground mt-1 leading-relaxed">
                                        {preset.description}
                                    </div>
                                </button>
                            ))}
                        </div>
                        <p className="text-xs text-muted-foreground leading-relaxed">
                            Endpoint、API Key 和模型按供应商单独保存；代理、调试、长上下文、最大 Tokens 与质检规则仍为全局共享。
                        </p>
                    </div>

                    <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
                        <div className="space-y-2">
                            <label className="text-sm font-medium text-muted-foreground">API Endpoint</label>
                            <input
                                type="text"
                                value={endpoint}
                                onChange={(e) => setEndpoint(e.target.value)}
                                placeholder={getProviderPreset(provider).endpoint || 'https://your-openai-compatible-host'}
                                className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                            />
                        </div>

                        <div className="space-y-2">
                            <label className="text-sm font-medium text-muted-foreground">API Key</label>
                            <div className="relative">
                                <input
                                    type={showKey ? 'text' : 'password'}
                                    value={apiKey}
                                    onChange={(e) => setApiKey(e.target.value)}
                                    placeholder="sk-..."
                                    className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 pr-10 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                                />
                                <button
                                    type="button"
                                    onClick={() => setShowKey(!showKey)}
                                    className="absolute right-3 top-1/2 -translate-y-1/2 text-muted-foreground hover:text-foreground transition-colors"
                                    title={showKey ? '隐藏' : '显示'}
                                >
                                    {showKey ? <EyeOff className="w-4 h-4" /> : <Eye className="w-4 h-4" />}
                                </button>
                            </div>
                        </div>
                    </div>

                    {provider === 'deepseek' && (
                        <div className="rounded-lg border border-blue-500/20 bg-blue-500/10 px-4 py-3 text-sm text-blue-200">
                            DeepSeek 官方 OpenAI-compatible endpoint 建议填写 https://api.deepseek.com，程序会自动补齐 /chat/completions 与 /models。
                        </div>
                    )}

                    {provider === 'custom' && (
                        <div className="rounded-lg border border-amber-500/20 bg-amber-500/10 px-4 py-3 text-sm text-amber-200">
                            自定义兼容端需要支持 OpenAI Chat Completions 协议、Bearer Key、/models 与 SSE 流式响应。
                        </div>
                    )}

                    <div className="space-y-3 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div>
                            <label className="text-sm font-medium text-muted-foreground">模型接口协议</label>
                            <p className="text-xs text-muted-foreground mt-1">
                                默认使用 Chat Completions 兼容流；OpenAI Responses API 仅建议在 OpenAI 官方端点上用于通用聊天、初始化和大纲生成。
                            </p>
                        </div>
                        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                            {LLM_API_PROTOCOL_OPTIONS.map((option) => (
                                <button
                                    key={option.id}
                                    type="button"
                                    onClick={() => setApiProtocol(option.id)}
                                    className={cn(
                                        "text-left rounded-xl border px-4 py-3 transition-colors",
                                        apiProtocol === option.id
                                            ? "border-primary bg-primary/10 text-foreground"
                                            : "border-border/50 bg-background/40 hover:border-primary/40"
                                    )}
                                >
                                    <div className="font-medium text-sm">{option.label}</div>
                                    <div className="text-xs text-muted-foreground mt-1 leading-relaxed">
                                        {option.description}
                                    </div>
                                </button>
                            ))}
                        </div>
                        {apiProtocol === 'responses' && provider !== 'openai' && (
                            <div className="rounded-lg border border-amber-500/30 bg-amber-500/10 px-4 py-3 text-xs text-amber-700 dark:text-amber-300">
                                当前供应商更适合继续使用 Chat Completions 兼容流；DeepSeek、Qwen、Kimi、MiniMax、Grok 以及多数自定义网关通常不支持 OpenAI Responses SSE 事件格式。
                            </div>
                        )}
                        {apiProtocol === 'responses' && (
                            <div className="rounded-lg border border-blue-500/20 bg-blue-500/10 px-4 py-3 text-xs text-blue-700 dark:text-blue-300">
                                写作 Agent、工具调用和正文生成暂时仍走兼容流，避免 Responses 函数调用事件差异影响稳定性。
                            </div>
                        )}
                    </div>

                    <div className="space-y-3 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div className="flex items-center justify-between gap-4">
                            <div>
                                <label className="text-sm font-medium text-muted-foreground">模型请求代理</label>
                                <p className="text-xs text-muted-foreground mt-1">
                                    仅影响本应用发起的模型、模型列表和模型上下文请求。
                                </p>
                            </div>
                            <button
                                type="button"
                                onClick={() => setProxyEnabled(!proxyEnabled)}
                                className={cn(
                                    "relative inline-flex h-7 w-12 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors",
                                    proxyEnabled ? "bg-primary" : "bg-muted-foreground/30"
                                )}
                                title={proxyEnabled ? '关闭代理' : '启用代理'}
                            >
                                <span
                                    className={cn(
                                        "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow transition",
                                        proxyEnabled ? "translate-x-5" : "translate-x-0"
                                    )}
                                />
                            </button>
                        </div>
                        <input
                            type="text"
                            value={proxyUrl}
                            onChange={(e) => setProxyUrl(e.target.value)}
                            disabled={!proxyEnabled}
                            placeholder="socks5://127.0.0.1:10808 或 http://127.0.0.1:7890"
                            className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow disabled:opacity-50"
                        />
                    </div>

                    <div className="space-y-3 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div className="flex items-center justify-between gap-4">
                            <div>
                                <label className="text-sm font-medium text-muted-foreground flex items-center">
                                    <Maximize2 className="w-4 h-4 mr-2" />
                                    长上下文模式
                                </label>
                                <p className="text-xs text-muted-foreground mt-1">
                                    该模式不会发送额外 API 参数，而是在应用侧允许更长上下文包；输出长度由“最大输出 Tokens”控制。
                                </p>
                            </div>
                            <button
                                type="button"
                                onClick={() => setLongContextEnabled(!longContextEnabled)}
                                className={cn(
                                    "relative inline-flex h-7 w-12 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors",
                                    longContextEnabled ? "bg-primary" : "bg-muted-foreground/30"
                                )}
                                title={longContextEnabled ? '关闭长上下文模式' : '启用长上下文模式'}
                            >
                                <span
                                    className={cn(
                                        "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow transition",
                                        longContextEnabled ? "translate-x-5" : "translate-x-0"
                                    )}
                                />
                            </button>
                        </div>

                        <div className="rounded-lg border border-border/40 bg-background/50 px-4 py-3 text-xs text-muted-foreground leading-relaxed">
                            <div>
                                OpenAI 官方长上下文能力主要通过选择支持 1M 上下文的模型生效，例如 GPT-4.1 系列；Chat Completions 仍使用标准消息体和输出 token 参数。
                            </div>
                            <div className="mt-1">
                                DeepSeek 官方 V4 模型提供 1M 上下文，应使用 <span className="font-mono text-foreground">deepseek-v4-flash</span> 或 <span className="font-mono text-foreground">deepseek-v4-pro</span>，端点仍是 OpenAI-compatible Chat Completions。
                            </div>
                            {longContextEnabled && recommendedLongContextModel && !currentModelSupportsLongContext && (
                                <div className="mt-3 flex items-center justify-between gap-3 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-amber-700 dark:text-amber-300">
                                    <span>当前模型可能不是 1M 长上下文模型，建议切换到 {recommendedLongContextModel}。</span>
                                    <button
                                        type="button"
                                        onClick={() => setSelectedModel(recommendedLongContextModel)}
                                        className="shrink-0 rounded-md bg-amber-500/20 px-2.5 py-1 font-medium hover:bg-amber-500/30"
                                    >
                                        使用推荐
                                    </button>
                                </div>
                            )}
                        </div>
                    </div>

                    <div className="space-y-3 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div className="space-y-1">
                            <label className="text-sm font-medium text-muted-foreground">
                                最大输出 Tokens
                            </label>
                            <p className="text-xs text-muted-foreground">
                                写入模型请求的 max_tokens / max_completion_tokens，默认 32000；不做固定模型上限，具体是否可用以服务商和当前上下文预算为准。
                            </p>
                        </div>
                        <input
                            type="number"
                            inputMode="numeric"
                            min={LLM_MAX_TOKENS_MIN}
                            step={1024}
                            value={maxTokens}
                            onChange={(e) => setMaxTokens(e.target.value)}
                            onBlur={() => setMaxTokens(String(normalizeMaxTokens(maxTokens)))}
                            className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                        />
                    </div>

                    <div className="space-y-4 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div className="flex items-start justify-between gap-4">
                            <div>
                                <label className="text-sm font-medium text-muted-foreground flex items-center">
                                    <ShieldCheck className="w-4 h-4 mr-2" />
                                    写作质检规则
                                </label>
                                <p className="text-xs text-muted-foreground mt-1">
                                    控制确定性质检的阈值和 AI 味句式提醒；阻断项仍会阻止自动写入长期记忆。
                                </p>
                            </div>
                            <button
                                type="button"
                                onClick={() => setAiFlavorCheckEnabled(!aiFlavorCheckEnabled)}
                                className={cn(
                                    "relative inline-flex h-7 w-12 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors",
                                    aiFlavorCheckEnabled ? "bg-primary" : "bg-muted-foreground/30"
                                )}
                                title={aiFlavorCheckEnabled ? '关闭 AI 味句式检查' : '启用 AI 味句式检查'}
                            >
                                <span
                                    className={cn(
                                        "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow transition",
                                        aiFlavorCheckEnabled ? "translate-x-5" : "translate-x-0"
                                    )}
                                />
                            </button>
                        </div>

                        <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
                            <div>
                                <label className="text-xs text-muted-foreground">目标字数最低比例</label>
                                <input
                                    type="number"
                                    min={10}
                                    max={100}
                                    value={minTargetRatio}
                                    onChange={(e) => setMinTargetRatio(e.target.value)}
                                    className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                                />
                            </div>
                            <div>
                                <label className="text-xs text-muted-foreground">阻断短文阈值</label>
                                <input
                                    type="number"
                                    min={0}
                                    value={shortOutputBlockChars}
                                    onChange={(e) => setShortOutputBlockChars(e.target.value)}
                                    className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                                />
                            </div>
                            <div>
                                <label className="text-xs text-muted-foreground">偏短提醒阈值</label>
                                <input
                                    type="number"
                                    min={0}
                                    value={shortOutputWarnChars}
                                    onChange={(e) => setShortOutputWarnChars(e.target.value)}
                                    className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
                                />
                            </div>
                        </div>

                        <div>
                            <label className="text-xs text-muted-foreground">AI 味/模型自述句式</label>
                            <textarea
                                value={aiFlavorTerms}
                                onChange={(e) => setAiFlavorTerms(e.target.value)}
                                disabled={!aiFlavorCheckEnabled}
                                rows={4}
                                className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 disabled:opacity-50 resize-none"
                            />
                        </div>

                        <div>
                            <label className="text-xs text-muted-foreground">禁用词/禁用句式</label>
                            <textarea
                                value={forbiddenTerms}
                                onChange={(e) => setForbiddenTerms(e.target.value)}
                                rows={3}
                                className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
                                placeholder="每行一条；命中后按 custom_forbidden_phrase 规则处理"
                            />
                        </div>

                        <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                            <div>
                                <label className="text-xs text-muted-foreground">阻断级规则 code</label>
                                <textarea
                                    value={blockedRuleCodes}
                                    onChange={(e) => setBlockedRuleCodes(e.target.value)}
                                    rows={5}
                                    className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-xs font-mono focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
                                />
                            </div>
                            <div>
                                <label className="text-xs text-muted-foreground">提醒级规则 code</label>
                                <textarea
                                    value={warningRuleCodes}
                                    onChange={(e) => setWarningRuleCodes(e.target.value)}
                                    rows={5}
                                    className="mt-1 w-full bg-background border border-border/50 rounded-lg px-3 py-2 text-xs font-mono focus:outline-none focus:ring-2 focus:ring-primary/50 resize-none"
                                />
                            </div>
                        </div>

                        <div className="rounded-lg border border-border/40 bg-background/50 px-4 py-3 text-xs text-muted-foreground leading-relaxed">
                            <div>当前上下文预算：{longContextEnabled ? '长上下文包启用' : '标准上下文包'} · 最大输出 {normalizeMaxTokens(maxTokens).toLocaleString()} tokens。</div>
                            <div className="mt-1">每章实际输入大小会在写作页“上下文预览”中显示 hash、估算字符数和 token 预算。</div>
                        </div>
                    </div>

                    <div className="space-y-3 rounded-xl border border-border/50 bg-background/30 p-4">
                        <div className="flex items-center justify-between gap-4">
                            <div>
                                <label className="text-sm font-medium text-muted-foreground flex items-center">
                                    <Bug className="w-4 h-4 mr-2" />
                                    模型调试模式
                                </label>
                                <p className="text-xs text-muted-foreground mt-1">
                                    打开后记录模型请求 URL、状态、耗时和完整请求体；不会记录 API Key。
                                </p>
                            </div>
                            <button
                                type="button"
                                onClick={() => setDebugEnabled(!debugEnabled)}
                                className={cn(
                                    "relative inline-flex h-7 w-12 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors",
                                    debugEnabled ? "bg-primary" : "bg-muted-foreground/30"
                                )}
                                title={debugEnabled ? '关闭调试模式' : '启用调试模式'}
                            >
                                <span
                                    className={cn(
                                        "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow transition",
                                        debugEnabled ? "translate-x-5" : "translate-x-0"
                                    )}
                                />
                            </button>
                        </div>

                        <div className="rounded-lg border border-border/40 bg-background/50">
                            {debugEnabled && (
                                <div className="mx-4 mt-4 rounded-lg border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300 leading-relaxed">
                                    调试日志会展示完整请求体，可能包含小说正文、世界观设定和提示词。日志仅保存在当前内存中，排查完成后建议清空。
                                </div>
                            )}
                            <div className="flex items-center justify-between px-4 py-3 border-b border-border/40">
                                <div className="text-xs text-muted-foreground">
                                    最近日志 {llmDebugLogs.length} 条
                                </div>
                                <button
                                    type="button"
                                    onClick={clearLlmDebugLogs}
                                    disabled={llmDebugLogs.length === 0}
                                    className="inline-flex items-center text-xs text-muted-foreground hover:text-foreground disabled:opacity-40"
                                >
                                    <Trash2 className="w-3.5 h-3.5 mr-1" />
                                    清空
                                </button>
                            </div>
                            <div className="max-h-96 overflow-y-auto custom-scrollbar divide-y divide-border/30">
                                {llmDebugLogs.length === 0 ? (
                                    <div className="px-4 py-6 text-sm text-muted-foreground text-center">
                                        暂无模型请求日志
                                    </div>
                                ) : llmDebugLogs.map((log) => (
                                    <details key={log.id} className="group">
                                        <summary className="cursor-pointer list-none px-4 py-3 hover:bg-muted/30">
                                            <div className="flex items-center justify-between gap-3">
                                                <div className="min-w-0">
                                                    <div className="flex items-center gap-2 text-sm">
                                                        <span className={cn(
                                                            "px-2 py-0.5 rounded text-[10px] font-bold uppercase",
                                                            log.phase === 'error' ? "bg-destructive/10 text-destructive" :
                                                                log.phase === 'request' ? "bg-blue-500/10 text-blue-400" :
                                                                    "bg-green-500/10 text-green-400"
                                                        )}>
                                                            {log.phase}
                                                        </span>
                                                        <span className="font-medium">{log.label}</span>
                                                        {log.status && <span className="text-xs text-muted-foreground">HTTP {log.status}</span>}
                                                        {log.duration_ms !== null && log.duration_ms !== undefined && (
                                                            <span className="text-xs text-muted-foreground">{log.duration_ms}ms</span>
                                                        )}
                                                    </div>
                                                    <div className="text-xs text-muted-foreground truncate mt-1">
                                                        {log.timestamp} · {log.method} {log.url}
                                                    </div>
                                                </div>
                                                <button
                                                    type="button"
                                                    onClick={(event) => { event.preventDefault(); handleCopyLog(log); }}
                                                    className="p-1.5 rounded-md hover:bg-muted text-muted-foreground hover:text-foreground"
                                                    title="复制日志 JSON"
                                                >
                                                    <Copy className="w-3.5 h-3.5" />
                                                </button>
                                            </div>
                                        </summary>
                                        <div className="px-4 pb-4 space-y-3">
                                            {log.request_body !== undefined && (
                                                <div>
                                                    <div className="text-xs font-medium text-muted-foreground mb-1">Request Body</div>
                                                    <pre className="max-h-80 overflow-auto rounded-lg bg-black/40 border border-border/40 p-3 text-xs leading-relaxed whitespace-pre-wrap custom-scrollbar">
                                                        {formatDebugJson(log.request_body)}
                                                    </pre>
                                                </div>
                                            )}
                                            {log.detail !== undefined && (
                                                <div>
                                                    <div className="text-xs font-medium text-muted-foreground mb-1">Detail</div>
                                                    <pre className="max-h-56 overflow-auto rounded-lg bg-black/40 border border-border/40 p-3 text-xs leading-relaxed whitespace-pre-wrap custom-scrollbar">
                                                        {formatDebugJson(log.detail)}
                                                    </pre>
                                                </div>
                                            )}
                                        </div>
                                    </details>
                                ))}
                            </div>
                        </div>
                    </div>

                    <div className="space-y-2">
                        <div className="flex justify-between items-end">
                            <label className="text-sm font-medium text-muted-foreground">默认模型</label>
                            <button
                                onClick={handleFetchModels}
                                disabled={loading}
                                className="text-xs flex items-center text-primary hover:text-primary/80 transition-colors"
                            >
                                <RefreshCw className={`w-3 h-3 mr-1 ${loading ? 'animate-spin' : ''}`} />
                                获取可用模型
                            </button>
                        </div>
                        <select
                            value={selectedModel}
                            onChange={(e) => setSelectedModel(e.target.value)}
                            className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 appearance-none"
                        >
                            <option value="" disabled>请选择或直接输入模型名称</option>
                            {models.map(m => (
                                <option key={m} value={m}>{m}</option>
                            ))}
                        </select>
                        <input
                            type="text"
                            value={selectedModel}
                            onChange={(e) => setSelectedModel(e.target.value)}
                            placeholder="如果没有在列表中，可手动输入模型名称"
                            className="w-full mt-2 bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                        />
                    </div>

                    {/* 连通性测试 */}
                    <div className="pt-4 flex items-center gap-3">
                        <button
                            onClick={handleTestConnection}
                            disabled={testStatus === 'testing'}
                            className={cn(
                                "flex items-center px-5 py-2.5 rounded-lg transition-all duration-300 font-medium text-sm",
                                testStatus === 'success'
                                    ? "bg-green-500/10 text-green-500 border border-green-500/20"
                                    : testStatus === 'fail'
                                    ? "bg-destructive/10 text-destructive border border-destructive/20"
                                    : "bg-primary/10 text-primary border border-primary/20 hover:bg-primary/20"
                            )}
                        >
                            {testStatus === 'testing' ? (
                                <Loader2 className="w-4 h-4 mr-2 animate-spin" />
                            ) : testStatus === 'success' ? (
                                <Wifi className="w-4 h-4 mr-2" />
                            ) : testStatus === 'fail' ? (
                                <WifiOff className="w-4 h-4 mr-2" />
                            ) : (
                                <Wifi className="w-4 h-4 mr-2" />
                            )}
                            {testStatus === 'testing' ? '测试中...' : testStatus === 'success' ? '连接成功' : testStatus === 'fail' ? '连接失败' : '测试连接'}
                        </button>
                    </div>
                </div>
            </div>

            {/* 外观设置区块 */}
            <div className="glass-panel p-8 rounded-2xl mt-8 relative overflow-hidden">
                <h3 className="text-xl font-semibold mb-6 flex items-center">
                    外观与主题配置
                    <span className="ml-3 text-xs text-muted-foreground font-normal">
                        主题切换会即时生效并自动保存
                    </span>
                </h3>

                <div className="space-y-8 relative z-10">
                    <div className="flex items-center justify-between">
                        <div>
                            <h4 className="font-medium text-foreground">深色模式</h4>
                            <p className="text-sm text-muted-foreground mt-1">切换应用的深浅色外观以适应不同的光照环境</p>
                        </div>
                        <button
                            onClick={() => setDarkMode(!isDarkMode)}
                            className={cn(
                                "relative inline-flex h-8 w-14 shrink-0 cursor-pointer items-center rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-none focus-visible:ring-2 focus-visible:ring-primary focus-visible:ring-offset-2",
                                isDarkMode ? "bg-primary" : "bg-muted-foreground/30"
                            )}
                        >
                            <span
                                className={cn(
                                    "pointer-events-none inline-block h-6 w-6 transform rounded-full bg-white shadow-lg ring-0 transition duration-200 ease-in-out flex items-center justify-center",
                                    isDarkMode ? "translate-x-6" : "translate-x-0"
                                )}
                            >
                                {isDarkMode ? <Moon className="w-3.5 h-3.5 text-primary" /> : <Sun className="w-3.5 h-3.5 text-muted-foreground" />}
                            </span>
                        </button>
                    </div>

                    <div className="space-y-4">
                        <div>
                            <h4 className="font-medium text-foreground">主题色彩</h4>
                            <p className="text-sm text-muted-foreground mt-1">定制您最喜欢的主界面强调色</p>
                        </div>
                        <div className="flex flex-wrap gap-4">
                            {themes.map((t) => (
                                <button
                                    key={t.id}
                                    onClick={() => setThemeColor(t.id)}
                                    className={cn(
                                        "flex items-center space-x-2 px-4 py-2 rounded-xl border transition-all duration-200",
                                        themeColor === t.id
                                            ? "border-primary bg-primary/10 shadow-sm"
                                            : "border-border hover:border-primary/50 hover:bg-muted/50"
                                    )}
                                >
                                    <span className={cn("w-4 h-4 rounded-full shadow-sm", t.colorClass)} />
                                    <span className="text-sm font-medium">{t.label}</span>
                                </button>
                            ))}
                        </div>
                    </div>
                </div>
            </div>
        </div>
    );
}
