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
