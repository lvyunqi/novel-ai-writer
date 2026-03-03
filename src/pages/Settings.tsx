import { useState, useEffect } from 'react';
import { fetchModels } from '../lib/api';
import { Save, RefreshCw, Moon, Sun, CheckCircle2 } from 'lucide-react';
import { useAppStore } from '../store';
import { cn } from '../lib/utils';

/**
 * 设置与偏好页面
 * LLM 配置和外观主题全部通过 Zustand persist 自动持久化到 localStorage
 */
export function Settings() {
    const {
        isDarkMode, setDarkMode,
        themeColor, setThemeColor,
        llmEndpoint, setLlmEndpoint,
        llmApiKey, setLlmApiKey,
        llmModel, setLlmModel,
    } = useAppStore();

    // 本地临时编辑态 — 初始值从 store 加载
    const [endpoint, setEndpoint] = useState(llmEndpoint);
    const [apiKey, setApiKey] = useState(llmApiKey);
    const [selectedModel, setSelectedModel] = useState(llmModel);
    const [loading, setLoading] = useState(false);
    const [models, setModels] = useState<string[]>([]);
    const [message, setMessage] = useState('');
    const [saved, setSaved] = useState(false);

    // 当 store 变化时同步（例如多窗口）
    useEffect(() => {
        setEndpoint(llmEndpoint);
        setApiKey(llmApiKey);
        setSelectedModel(llmModel);
    }, [llmEndpoint, llmApiKey, llmModel]);

    const themes = [
        { id: 'blue', label: '默认蓝', colorClass: 'bg-blue-500' },
        { id: 'purple', label: '神秘紫', colorClass: 'bg-purple-500' },
        { id: 'green', label: '护眼绿', colorClass: 'bg-green-500' },
        { id: 'rose', label: '玫瑰红', colorClass: 'bg-rose-500' },
        { id: 'amber', label: '琥珀黄', colorClass: 'bg-amber-500' },
    ] as const;

    const handleFetchModels = async () => {
        if (!endpoint || !apiKey) {
            setMessage('请先填写 Endpoint 和 API Key');
            return;
        }
        setLoading(true);
        setMessage('正在获取模型列表...');

        const result = await fetchModels(endpoint, apiKey);
        if (result.success) {
            setModels(result.models);
            setMessage(`成功获取 ${result.models.length} 个模型`);
            if (result.models.length > 0 && !selectedModel) {
                setSelectedModel(result.models[0]);
            }
        } else {
            setMessage(`获取失败: ${result.error}`);
        }
        setLoading(false);
    };

    /**
     * 保存配置 — 写入 Zustand store，自动通过 persist 中间件同步到 localStorage
     */
    const handleSave = () => {
        setLlmEndpoint(endpoint);
        setLlmApiKey(apiKey);
        setLlmModel(selectedModel);
        setSaved(true);
        setMessage('');
        setTimeout(() => setSaved(false), 2500);
    };

    return (
        <div className="max-w-4xl mx-auto py-8">
            <h2 className="text-3xl font-bold mb-8">偏好设置</h2>

            <div className="glass-panel p-8 rounded-2xl relative overflow-hidden">
                {/* 背景装饰图案 */}
                <div className="absolute -top-24 -right-24 w-64 h-64 bg-primary/5 rounded-full blur-[80px] pointer-events-none" />

                <h3 className="text-xl font-semibold mb-6 flex items-center">
                    LLM 服务配置
                    <span className="ml-3 text-xs text-muted-foreground font-normal">
                        配置会自动保存到本地，重启后自动恢复
                    </span>
                </h3>

                <div className="space-y-6 relative z-10">
                    <div className="grid grid-cols-1 md:grid-cols-2 gap-6">
                        <div className="space-y-2">
                            <label className="text-sm font-medium text-muted-foreground">API Endpoint</label>
                            <input
                                type="text"
                                value={endpoint}
                                onChange={(e) => setEndpoint(e.target.value)}
                                placeholder="https://api.openai.com/v1"
                                className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                            />
                        </div>

                        <div className="space-y-2">
                            <label className="text-sm font-medium text-muted-foreground">API Key</label>
                            <input
                                type="password"
                                value={apiKey}
                                onChange={(e) => setApiKey(e.target.value)}
                                placeholder="sk-..."
                                className="w-full bg-background border border-border/50 rounded-lg px-4 py-2.5 focus:outline-none focus:ring-2 focus:ring-primary/50 transition-shadow"
                            />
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

                    {message && (
                        <div className="p-3 text-sm bg-primary/10 text-primary rounded-lg border border-primary/20">
                            {message}
                        </div>
                    )}

                    <div className="pt-4 flex justify-end">
                        <button
                            onClick={handleSave}
                            className={cn(
                                "flex items-center px-6 py-2.5 rounded-lg transition-all duration-300 font-medium shadow-lg",
                                saved
                                    ? "bg-green-500 text-white shadow-green-500/20"
                                    : "bg-primary text-primary-foreground hover:bg-primary/90 shadow-primary/20"
                            )}
                        >
                            {saved ? (
                                <>
                                    <CheckCircle2 className="w-4 h-4 mr-2" />
                                    已保存 ✓
                                </>
                            ) : (
                                <>
                                    <Save className="w-4 h-4 mr-2" />
                                    保存配置
                                </>
                            )}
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
