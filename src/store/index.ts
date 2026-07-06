import { create } from 'zustand'
import { persist, createJSONStorage, StateStorage } from 'zustand/middleware'
import { load } from '@tauri-apps/plugin-store'
import { DEFAULT_LLM_API_PROTOCOL, DEFAULT_LLM_MAX_TOKENS, normalizeMaxTokens, type LlmApiProtocol, type LlmProvider } from '../lib/llmProviders'

// 延迟初始化 Tauri 本地文件 Store
const tauriStorePromise = load('settings.json')

// 实现 Zustand 的自定义异步存储引擎
const tauriStorage: StateStorage = {
    getItem: async (name: string): Promise<string | null> => {
        const store = await tauriStorePromise;
        const value = await store.get<string>(name);
        return value || null;
    },
    setItem: async (name: string, value: string): Promise<void> => {
        const store = await tauriStorePromise;
        await store.set(name, value);
        await store.save();
    },
    removeItem: async (name: string): Promise<void> => {
        const store = await tauriStorePromise;
        await store.delete(name);
        await store.save();
    }
};

export type ActivePanel =
    | 'dashboard'
    | 'write'
    | 'outline'
    | 'knowledge'
    | 'settings'
    | 'terminal'
    | 'prompts'
    | 'progress'
    | 'summaries'
    | 'inspiration'
    | 'skills'
    | 'about'

export interface LlmDebugLog {
    id: string
    timestamp: string
    label: string
    phase: 'request' | 'response' | 'error' | 'stream_complete' | string
    method: string
    url: string
    status?: number | null
    duration_ms?: number | null
    request_body?: unknown
    detail?: unknown
}

export interface QualityRuleConfig {
    /** 是否检查 AI 味/模型自述句式 */
    aiFlavorCheckEnabled: boolean
    /** AI 味/模型自述句式，逗号或换行分隔 */
    aiFlavorTerms: string
    /** 用户配置的禁用词/句式，逗号或换行分隔 */
    forbiddenTerms: string
    /** 强制视为阻断的质检 issue code */
    blockedRuleCodes: string
    /** 强制视为提醒的质检 issue code */
    warningRuleCodes: string
    /** 低于目标字数多少比例时提示 */
    minTargetRatio: number
    /** 低于多少有效字数直接阻断 */
    shortOutputBlockChars: number
    /** 低于多少有效字数提示偏短 */
    shortOutputWarnChars: number
}

export interface LlmProviderConfig {
    endpoint: string
    apiKey: string
    model: string
}

export type LlmProviderConfigMap = Partial<Record<LlmProvider, LlmProviderConfig>>

export const DEFAULT_QUALITY_RULE_CONFIG: QualityRuleConfig = {
    aiFlavorCheckEnabled: true,
    aiFlavorTerms: '作为AI\n作为 ai\n语言模型\n我将根据\n以下是',
    forbiddenTerms: '',
    blockedRuleCodes: [
        'story_tag_unclosed',
        'story_tag_malformed',
        'story_tag_empty',
        'empty_output',
        'too_short_output',
        'repeated_phrase_loop',
        'character_state_conflict',
        'plot_thread_regression',
    ].join('\n'),
    warningRuleCodes: [
        'story_tag_missing',
        'short_output_warning',
        'below_target_words',
        'engineering_term_leak',
        'ai_flavor_phrase',
        'markdown_or_json_leak',
        'opening_bridge_missing',
        'required_beats_missing',
        'timeline_order_anomaly',
        'custom_forbidden_phrase',
    ].join('\n'),
    minTargetRatio: 0.65,
    shortOutputBlockChars: 200,
    shortOutputWarnChars: 600,
}

interface AppState {
    /** 当前加载的小说项目路径 */
    projectPath: string | null
    /** 当前项目的书名 */
    bookTitle: string | null
    /** 当前激活的侧边栏面板 */
    activePanel: ActivePanel
    /** 侧边栏是否收起 */
    isSidebarCollapsed: boolean
    /** 是否为暗色模式 */
    isDarkMode: boolean
    /** 当前主题色 */
    themeColor: 'blue' | 'purple' | 'green' | 'rose' | 'amber'

    // LLM 配置 (持久化保存)
    /** LLM 供应商预设 */
    llmProvider: LlmProvider
    /** API Endpoint */
    llmEndpoint: string
    /** API Key */
    llmApiKey: string
    /** 默认使用的模型名称 */
    llmModel: string
    /** 每个渠道独立保存的 endpoint/key/model，避免切换“其他”时覆盖官方渠道配置 */
    llmProviderConfigs: LlmProviderConfigMap
    /** 是否为模型请求启用代理 */
    llmProxyEnabled: boolean
    /** 模型请求代理地址，支持 http/https/socks5 */
    llmProxyUrl: string
    /** 是否开启模型请求调试日志 */
    llmDebugEnabled: boolean
    /** 是否允许应用在支持模型上使用长上下文预算 */
    llmLongContextEnabled: boolean
    /** 通用流式请求协议；写作 Agent 带工具调用路径暂时仍固定使用 Chat Completions */
    llmApiProtocol: LlmApiProtocol
    /** 模型请求最大输出 token 数 */
    llmMaxTokens: number
    /** 最近的模型请求调试日志，仅保存在内存中 */
    llmDebugLogs: LlmDebugLog[]
    /** 写作质检规则配置 */
    qualityRuleConfig: QualityRuleConfig
    /** 写作时是否启用 skill 注入 */
    writingSkillInjectionEnabled: boolean
    /** 是否自动为当前项目维护独立风格 skill */
    projectStyleSkillEnabled: boolean
    /** 保存章节后是否把正文沉淀为本项目风格样本 */
    projectStyleSkillAutoUpdate: boolean

    /** 最近打开的项目路径列表 (最多5个) */
    recentProjects: string[]

    /** 从大纲编辑器跳转到写作页时，待自动选中的章节 ID */
    pendingChapterId: string | null

    /** 写作时激活的技能ID列表 */
    activeSkillIds: string[]

    // Actions
    setProjectPath: (path: string | null) => void
    setBookTitle: (title: string | null) => void
    setActivePanel: (panel: ActivePanel) => void
    setPendingChapterId: (id: string | null) => void
    toggleSidebar: () => void
    setDarkMode: (isDark: boolean) => void
    setThemeColor: (color: 'blue' | 'purple' | 'green' | 'rose' | 'amber') => void
    setLlmProvider: (provider: LlmProvider) => void
    setLlmEndpoint: (endpoint: string) => void
    setLlmApiKey: (key: string) => void
    setLlmModel: (model: string) => void
    setLlmProviderConfig: (provider: LlmProvider, config: LlmProviderConfig) => void
    setLlmProxyEnabled: (enabled: boolean) => void
    setLlmProxyUrl: (url: string) => void
    setLlmDebugEnabled: (enabled: boolean) => void
    setLlmLongContextEnabled: (enabled: boolean) => void
    setLlmApiProtocol: (protocol: LlmApiProtocol) => void
    setLlmMaxTokens: (tokens: number) => void
    addLlmDebugLog: (log: LlmDebugLog) => void
    clearLlmDebugLogs: () => void
    setQualityRuleConfig: (config: Partial<QualityRuleConfig>) => void
    setWritingSkillInjectionEnabled: (enabled: boolean) => void
    setProjectStyleSkillEnabled: (enabled: boolean) => void
    setProjectStyleSkillAutoUpdate: (enabled: boolean) => void
    addRecentProject: (path: string) => void
    setActiveSkillIds: (ids: string[]) => void
}

/**
 * 全局应用状态 — 使用 Zustand persist 和 Tauri Plugin Store 持久化到本地文件 (settings.json)
 */
export const useAppStore = create<AppState>()(
    persist(
        (set) => ({
            projectPath: null,
            bookTitle: null,
            activePanel: 'dashboard',
            isSidebarCollapsed: false,
            isDarkMode: false,
            themeColor: 'blue',

            // LLM 配置默认值
            llmProvider: 'openai',
            llmEndpoint: 'https://api.openai.com/v1',
            llmApiKey: '',
            llmModel: '',
            llmProviderConfigs: {
                openai: { endpoint: 'https://api.openai.com/v1', apiKey: '', model: '' },
                deepseek: { endpoint: 'https://api.deepseek.com', apiKey: '', model: 'deepseek-v4-flash' },
                custom: { endpoint: '', apiKey: '', model: '' },
            },
            llmProxyEnabled: false,
            llmProxyUrl: 'socks5://127.0.0.1:10808',
            llmDebugEnabled: false,
            llmLongContextEnabled: false,
            llmApiProtocol: DEFAULT_LLM_API_PROTOCOL,
            llmMaxTokens: DEFAULT_LLM_MAX_TOKENS,
            llmDebugLogs: [],
            qualityRuleConfig: DEFAULT_QUALITY_RULE_CONFIG,
            writingSkillInjectionEnabled: true,
            projectStyleSkillEnabled: false,
            projectStyleSkillAutoUpdate: false,

            recentProjects: [],
            pendingChapterId: null,
            activeSkillIds: [],

            setProjectPath: (path) => set({ projectPath: path }),
            setPendingChapterId: (id) => set({ pendingChapterId: id }),
            setBookTitle: (title) => set({ bookTitle: title }),
            setActivePanel: (panel) => set({ activePanel: panel }),
            toggleSidebar: () => set((state) => ({ isSidebarCollapsed: !state.isSidebarCollapsed })),
            setDarkMode: (isDark) => set({ isDarkMode: isDark }),
            setThemeColor: (color) => set({ themeColor: color }),
            setLlmProvider: (provider) => set({ llmProvider: provider }),
            setLlmEndpoint: (endpoint) => set({ llmEndpoint: endpoint }),
            setLlmApiKey: (key) => set({ llmApiKey: key }),
            setLlmModel: (model) => set({ llmModel: model }),
            setLlmProviderConfig: (provider, config) => set((state) => ({
                llmProviderConfigs: {
                    ...state.llmProviderConfigs,
                    [provider]: {
                        ...state.llmProviderConfigs[provider],
                        ...config,
                    },
                },
            })),
            setLlmProxyEnabled: (enabled) => set({ llmProxyEnabled: enabled }),
            setLlmProxyUrl: (url) => set({ llmProxyUrl: url }),
            setLlmDebugEnabled: (enabled) => set({ llmDebugEnabled: enabled }),
            setLlmLongContextEnabled: (enabled) => set({ llmLongContextEnabled: enabled }),
            setLlmApiProtocol: (protocol) => set({ llmApiProtocol: protocol }),
            setLlmMaxTokens: (tokens) => set({ llmMaxTokens: normalizeMaxTokens(tokens) }),
            addLlmDebugLog: (log) => set((state) => ({
                llmDebugLogs: [log, ...state.llmDebugLogs].slice(0, 80)
            })),
            clearLlmDebugLogs: () => set({ llmDebugLogs: [] }),
            setQualityRuleConfig: (config) => set((state) => ({
                qualityRuleConfig: {
                    ...DEFAULT_QUALITY_RULE_CONFIG,
                    ...state.qualityRuleConfig,
                    ...config,
                }
            })),
            setWritingSkillInjectionEnabled: (enabled) => set({ writingSkillInjectionEnabled: enabled }),
            setProjectStyleSkillEnabled: (enabled) => set({ projectStyleSkillEnabled: enabled }),
            setProjectStyleSkillAutoUpdate: (enabled) => set({ projectStyleSkillAutoUpdate: enabled }),
            setActiveSkillIds: (ids) => set({ activeSkillIds: ids }),
            addRecentProject: (path) => set((state) => {
                const filtered = state.recentProjects.filter(p => p !== path)
                return { recentProjects: [path, ...filtered].slice(0, 5) }
            }),
        }),
        {
            name: 'ai-novel-writer-config', // 存储键名
            storage: createJSONStorage(() => tauriStorage), // 替换 localStorage 为 Tauri 插件
            // 只持久化需要保存的字段
            partialize: (state) => ({
                projectPath: state.projectPath,
                isDarkMode: state.isDarkMode,
                themeColor: state.themeColor,
                isSidebarCollapsed: state.isSidebarCollapsed,
                llmProvider: state.llmProvider,
                llmEndpoint: state.llmEndpoint,
                llmApiKey: state.llmApiKey,
                llmModel: state.llmModel,
                llmProviderConfigs: state.llmProviderConfigs,
                llmProxyEnabled: state.llmProxyEnabled,
                llmProxyUrl: state.llmProxyUrl,
                llmDebugEnabled: state.llmDebugEnabled,
                llmLongContextEnabled: state.llmLongContextEnabled,
                llmApiProtocol: state.llmApiProtocol,
                llmMaxTokens: normalizeMaxTokens(state.llmMaxTokens),
                qualityRuleConfig: {
                    ...DEFAULT_QUALITY_RULE_CONFIG,
                    ...state.qualityRuleConfig,
                },
                writingSkillInjectionEnabled: state.writingSkillInjectionEnabled,
                projectStyleSkillEnabled: state.projectStyleSkillEnabled,
                projectStyleSkillAutoUpdate: state.projectStyleSkillAutoUpdate,
                recentProjects: state.recentProjects,
                activeSkillIds: state.activeSkillIds,
            }),
            merge: (persistedState, currentState) => {
                const persisted = (persistedState ?? {}) as Partial<AppState>;
                return {
                    ...currentState,
                    ...persisted,
                    llmProviderConfigs: {
                        ...currentState.llmProviderConfigs,
                        ...(persisted.llmProviderConfigs ?? {}),
                    },
                    llmApiProtocol: persisted.llmApiProtocol ?? currentState.llmApiProtocol,
                    llmMaxTokens: normalizeMaxTokens(persisted.llmMaxTokens ?? currentState.llmMaxTokens),
                    qualityRuleConfig: {
                        ...DEFAULT_QUALITY_RULE_CONFIG,
                        ...currentState.qualityRuleConfig,
                        ...(persisted.qualityRuleConfig ?? {}),
                    },
                };
            },
        }
    )
)
