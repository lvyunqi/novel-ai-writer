import { useState, useEffect, useRef, useCallback } from 'react';
import { fetchModels } from '../lib/api';
import { RefreshCw, Moon, Sun, CheckCircle2, Eye, EyeOff, Wifi, WifiOff, Loader2 } from 'lucide-react';
import { useAppStore } from '../store';
import { cn } from '../lib/utils';
import { showToast } from '../components/ui/ToastContainer';
import { getProviderPreset, LLM_PROVIDER_PRESETS, type LlmProvider } from '../lib/llmProviders';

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
        llmProxyEnabled, setLlmProxyEnabled,
        llmProxyUrl, setLlmProxyUrl,
    } = useAppStore();

    // 本地编辑态
    const [provider, setProvider] = useState<LlmProvider>(llmProvider);
    const [endpoint, setEndpoint] = useState(llmEndpoint);
    const [apiKey, setApiKey] = useState(llmApiKey);
    const [selectedModel, setSelectedModel] = useState(llmModel);
    const [proxyEnabled, setProxyEnabled] = useState(llmProxyEnabled);
    const [proxyUrl, setProxyUrl] = useState(llmProxyUrl);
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
        setProvider(llmProvider);
        setEndpoint(llmEndpoint);
        setApiKey(llmApiKey);
        setSelectedModel(llmModel);
        setProxyEnabled(llmProxyEnabled);
        setProxyUrl(llmProxyUrl);
    }, [llmProvider, llmEndpoint, llmApiKey, llmModel, llmProxyEnabled, llmProxyUrl]);

    // 自动保存：每次本地编辑态变化后 1.5 秒自动同步到 store
    const scheduleAutoSave = useCallback(() => {
        if (autoSaveRef.current) clearTimeout(autoSaveRef.current);
        autoSaveRef.current = setTimeout(() => {
            setLlmProvider(provider);
            setLlmEndpoint(endpoint);
            setLlmApiKey(apiKey);
            setLlmModel(selectedModel);
            setLlmProxyEnabled(proxyEnabled);
            setLlmProxyUrl(proxyUrl);
            setAutoSaved(true);
            setTimeout(() => setAutoSaved(false), 2500);
        }, 1500);
    }, [provider, endpoint, apiKey, selectedModel, proxyEnabled, proxyUrl, setLlmProvider, setLlmEndpoint, setLlmApiKey, setLlmModel, setLlmProxyEnabled, setLlmProxyUrl]);

    useEffect(() => {
        scheduleAutoSave();
        return () => { if (autoSaveRef.current) clearTimeout(autoSaveRef.current); };
    }, [provider, endpoint, apiKey, selectedModel, proxyEnabled, proxyUrl, scheduleAutoSave]);

    const handleProviderChange = (nextProvider: LlmProvider) => {
        const preset = getProviderPreset(nextProvider);
        setProvider(nextProvider);
        setModels([]);
        if (nextProvider !== 'custom') {
            setEndpoint(preset.endpoint);
            if (!selectedModel || provider !== nextProvider) {
                setSelectedModel(preset.defaultModel);
            }
        }
    };

    const themes = [
        { id: 'blue', label: '默认蓝', colorClass: 'bg-blue-500' },
        { id: 'purple', label: '神秘紫', colorClass: 'bg-purple-500' },
        { id: 'green', label: '护眼绿', colorClass: 'bg-green-500' },
        { id: 'rose', label: '玫瑰红', colorClass: 'bg-rose-500' },
        { id: 'amber', label: '琥珀黄', colorClass: 'bg-amber-500' },
    ] as const;

    const handleFetchModels = async () => {
        if (!endpoint || !apiKey) {
            showToast('请先填写 Endpoint 和 API Key', 'warning');
            return;
        }
        setLoading(true);

        const result = await fetchModels(endpoint, apiKey, proxyEnabled, proxyUrl);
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
            const result = await fetchModels(endpoint, apiKey, proxyEnabled, proxyUrl);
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
