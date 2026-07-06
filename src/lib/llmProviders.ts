export type LlmProvider = 'openai' | 'deepseek' | 'custom'
export type LlmApiProtocol = 'chat_completions' | 'responses'

export interface LlmProviderPreset {
    id: LlmProvider
    label: string
    endpoint: string
    defaultModel: string
    description: string
}

export const DEFAULT_LLM_MAX_TOKENS = 32000
export const LLM_MAX_TOKENS_MIN = 1
export const LLM_MAX_TOKENS_TRANSPORT_MAX = 4_294_967_295
export const DEFAULT_LLM_API_PROTOCOL: LlmApiProtocol = 'chat_completions'

export const LLM_API_PROTOCOL_OPTIONS: Array<{
    id: LlmApiProtocol
    label: string
    description: string
}> = [
    {
        id: 'chat_completions',
        label: 'Chat Completions 兼容流',
        description: '默认协议，适合 OpenAI-compatible 网关、DeepSeek、Qwen、Kimi、MiniMax、Grok 等兼容接口。',
    },
    {
        id: 'responses',
        label: 'OpenAI Responses API',
        description: 'OpenAI 官方新流式协议，当前用于通用聊天/初始化/大纲流式生成；带工具调用的写作 Agent 仍走兼容流。',
    },
]

export const LLM_PROVIDER_PRESETS: Record<LlmProvider, LlmProviderPreset> = {
    openai: {
        id: 'openai',
        label: 'OpenAI',
        endpoint: 'https://api.openai.com/v1',
        defaultModel: 'gpt-4o',
        description: 'OpenAI 官方 Chat Completions 兼容接口',
    },
    deepseek: {
        id: 'deepseek',
        label: 'DeepSeek',
        endpoint: 'https://api.deepseek.com',
        defaultModel: 'deepseek-v4-flash',
        description: 'DeepSeek 官方 OpenAI-compatible 接口',
    },
    custom: {
        id: 'custom',
        label: '自定义兼容端',
        endpoint: '',
        defaultModel: '',
        description: 'OpenAI-compatible 网关、代理或聚合服务',
    },
}

export function getProviderPreset(provider: LlmProvider): LlmProviderPreset {
    return LLM_PROVIDER_PRESETS[provider] ?? LLM_PROVIDER_PRESETS.custom
}

export function getFallbackModel(provider: LlmProvider, endpoint: string): string {
    const normalizedEndpoint = endpoint.toLowerCase()
    if (provider === 'deepseek' || normalizedEndpoint.includes('deepseek')) {
        return LLM_PROVIDER_PRESETS.deepseek.defaultModel
    }
    if (provider === 'custom') {
        return LLM_PROVIDER_PRESETS.custom.defaultModel
    }
    return LLM_PROVIDER_PRESETS.openai.defaultModel
}

export function getFallbackEndpoint(provider: LlmProvider, endpoint: string): string {
    const trimmedEndpoint = endpoint.trim()
    if (trimmedEndpoint) {
        return trimmedEndpoint
    }
    return getProviderPreset(provider).endpoint
}

export function getLongContextModel(provider: LlmProvider, endpoint: string): string {
    const normalizedEndpoint = endpoint.toLowerCase()
    if (provider === 'deepseek' || normalizedEndpoint.includes('deepseek')) {
        return 'deepseek-v4-flash'
    }
    if (provider === 'openai' || normalizedEndpoint.includes('openai.com')) {
        return 'gpt-4.1'
    }
    return ''
}

export function prefersLongContextModel(provider: LlmProvider, endpoint: string, model: string): boolean {
    const modelLower = model.toLowerCase()
    const endpointLower = endpoint.toLowerCase()
    if (provider === 'deepseek' || endpointLower.includes('deepseek')) {
        return modelLower.startsWith('deepseek-v4')
    }
    if (provider === 'openai' || endpointLower.includes('openai.com')) {
        return modelLower.startsWith('gpt-4.1')
    }
    return false
}

export function normalizeMaxTokens(value: unknown, fallback = DEFAULT_LLM_MAX_TOKENS): number {
    const numeric = typeof value === 'string'
        ? value.trim() === '' ? fallback : Number(value.trim())
        : Number(value)
    if (!Number.isFinite(numeric)) {
        return fallback
    }
    return Math.min(LLM_MAX_TOKENS_TRANSPORT_MAX, Math.max(LLM_MAX_TOKENS_MIN, Math.floor(numeric)))
}
