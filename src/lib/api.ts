import { invoke } from '@tauri-apps/api/core';

export interface FetchModelsResult {
    success: boolean;
    models: string[];
    error?: string;
}

export interface LoadProjectResult {
    success: boolean;
    name: string;
    path: string;
    error?: string;
    book_title?: string;
}

/**
 * 获取LLM服务可用模型列表
 * @param endpoint LLM API 接口地址
 * @param apiKey API 密钥
 */
export async function fetchModels(endpoint: string, apiKey: string): Promise<FetchModelsResult> {
    try {
        return await invoke<FetchModelsResult>('fetch_models', { endpoint, apiKey });
    } catch (error) {
        console.error('Fetch models error:', error);
        return { success: false, models: [], error: String(error) };
    }
}

/**
 * 加载本地小说项目
 * @param path 项目绝对路径
 */
export async function loadProject(path: string): Promise<LoadProjectResult> {
    try {
        return await invoke<LoadProjectResult>('load_project', { path });
    } catch (error) {
        console.error('Load project error:', error);
        return { success: false, name: '', path: '', error: String(error) };
    }
}

// ---- 以下为新增的配置管理与章节读写接口 ----

export interface GenericResult {
    success: boolean;
    data?: string;
    error?: string;
}

export interface ChapterEntry {
    filename: string;
    title: string;
    volume: string;
}

/** 读取项目配置 YAML */
export async function readConfig(projectPath: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('read_config', { projectPath });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 保存项目配置 YAML */
export async function saveConfig(projectPath: string, content: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('save_config', { projectPath, content });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 列出所有章节 */
export async function listChapters(projectPath: string): Promise<ChapterEntry[]> {
    try {
        return await invoke<ChapterEntry[]>('list_chapters', { projectPath });
    } catch (error) {
        console.error('List chapters error:', error);
        return [];
    }
}

/** 读取单个章节内容 */
export async function readChapter(projectPath: string, volume: string, filename: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('read_chapter', { projectPath, volume, filename });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 保存章节内容 */
export async function saveChapter(projectPath: string, volume: string, filename: string, content: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('save_chapter', { projectPath, volume, filename, content });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 导出整个项目为TXT文件 */
export async function exportProjectToTxt(projectPath: string, targetFilePath: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('export_project_to_txt', { projectPath, targetFilePath });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

// ---- 知识库相关接口 ----

export interface KnowledgeEntry {
    id: string;
    category: string;
    name: string;
    description: string;
    attributes: Record<string, unknown>;
    first_appearance: string;
    last_updated: string;
    related_entries: string[];
}

/** 列出知识库条目 */
export async function listKnowledgeEntries(projectPath: string, category?: string): Promise<KnowledgeEntry[]> {
    try {
        return await invoke<KnowledgeEntry[]>('list_knowledge_entries', { projectPath, category });
    } catch (error) {
        console.error('List knowledge entries error:', error);
        return [];
    }
}

/** 搜索知识库 */
export async function searchKnowledge(projectPath: string, query: string, category?: string): Promise<KnowledgeEntry[]> {
    try {
        return await invoke<KnowledgeEntry[]>('search_knowledge', { projectPath, query, category });
    } catch (error) {
        console.error('Search knowledge error:', error);
        return [];
    }
}

/** 清理知识库中的重复条目 */
export async function deduplicateKnowledge(projectPath: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('deduplicate_knowledge', { projectPath });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

// ---- 人物状态相关接口 ----

export interface CharacterStateSnapshot {
    character_id: string;
    character_name: string;
    chapter_ref: string;
    snapshot: {
        emotional_state: string;
        physical_state: string;
        power_level: string;
        key_possessions: string[];
        location: string;
        current_goals: string[];
        secrets_known: string[];
    };
    created_at: string;
}

/** 列出人物状态快照 */
export async function listCharacterStates(projectPath: string, characterName?: string, chapterRef?: string): Promise<CharacterStateSnapshot[]> {
    try {
        return await invoke<CharacterStateSnapshot[]>('list_character_states', { projectPath, characterName, chapterRef });
    } catch (error) {
        console.error('List character states error:', error);
        return [];
    }
}

/** 获取角色最新状态 */
export async function getLatestCharacterState(projectPath: string, characterName: string): Promise<CharacterStateSnapshot | null> {
    try {
        return await invoke<CharacterStateSnapshot | null>('get_latest_character_state', { projectPath, characterName });
    } catch (error) {
        console.error('Get latest character state error:', error);
        return null;
    }
}

/** 保存人物状态快照 */
export async function saveCharacterState(projectPath: string, stateJson: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('save_character_state', { projectPath, stateJson });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}
