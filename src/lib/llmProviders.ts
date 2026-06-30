export type LlmProvider = 'openai' | 'deepseek' | 'custom'

export interface LlmProviderPreset {
    id: LlmProvider
    label: string
    endpoint: string
    defaultModel: string
    description: string
}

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
