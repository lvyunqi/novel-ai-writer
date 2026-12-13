import { invoke } from '@tauri-apps/api/core';

export interface AgentRunEvent {
    generation_id: string;
    sequence: number;
    elapsed_ms?: number;
    event_type: 'started' | 'action' | 'token' | 'reasoning' | 'done';
    payload: string | {
        status: string;
        error?: string;
        metrics?: {
            sources?: Array<{ source: string; line_start: number; line_end: number }>;
            research_rounds: number;
            resumed: boolean;
            revision_attempted: boolean;
            revised: boolean;
            missing_literal_count?: number;
            blocked_rule_codes?: string[];
            uncovered_beat_numbers?: number[] | null;
            semantic_issue_codes?: string[] | null;
            semantic_review_enabled?: boolean;
            semantic_review_status?: 'pass' | 'warning' | 'blocked' | null;
            semantic_review_score?: number | null;
            semantic_issue_count?: number | null;
            semantic_beats_total?: number | null;
            semantic_beats_covered?: number | null;
            compacted: number;
            elapsed_ms: number;
            total_tokens: number | null;
            tool_names: string[];
            tool_results: boolean[];
            search_status: 'found' | 'empty' | 'invalid_query' | 'failed' | null;
        };
    };
}

export interface AgentRunSnapshot {
    generation_id: string;
    status: 'running' | 'cancelled' | 'failed' | 'completed';
    first_sequence: number;
    last_sequence: number;
    cancelled: boolean;
}

export const getAgentRunSnapshot = (generationId: string) =>
    invoke<AgentRunSnapshot | null>('get_agent_run_snapshot', { generationId });

export const getAgentRunEvents = (generationId: string, afterSequence: number) =>
    invoke<AgentRunEvent[]>('get_agent_run_events', { generationId, afterSequence, limit: 250 });

export async function cancelAgentWrite(generationId: string): Promise<boolean> {
    try {
        return await invoke<boolean>('cancel_agent_run', { generationId });
    } catch (error) {
        console.error('Cancel agent generation error:', error);
        return false;
    }
}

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

export interface MobileProjectEntry {
    name: string;
    title: string;
    path: string;
    volume_count: number;
    chapter_count: number;
    modified_at: number;
}

export interface ProjectBackupResult {
    path: string;
    name: string;
    title?: string;
}

export interface UpdateArtifactInfo {
    name: string;
    filename: string;
    os: string;
    arch: string;
    target: string;
    kind: string;
    url: string;
    sha256: string;
    size_bytes: number;
    install_hint: string;
}

export interface UpdateReleaseNote {
    version: string;
    tag: string;
    released_at: string;
    title: string;
    summary: string;
    changelog: string[];
    requires_restart: boolean;
    commit_short: string;
}

export interface AppUpdateInfo {
    current_version: string;
    latest_version: string;
    latest_tag: string;
    update_available: boolean;
    channel: string;
    released_at: string;
    summary: string;
    changelog: string[];
    update_history: UpdateReleaseNote[];
    selected_artifact?: UpdateArtifactInfo | null;
    artifacts: UpdateArtifactInfo[];
    manifest_url: string;
}

/**
 * 获取LLM服务可用模型列表
 * @param endpoint LLM API 接口地址
 * @param apiKey API 密钥
 */
export async function fetchModels(
    endpoint: string,
    apiKey: string,
    proxyEnabled?: boolean,
    proxyUrl?: string,
    llmDebugEnabled?: boolean
): Promise<FetchModelsResult> {
    try {
        return await invoke<FetchModelsResult>('fetch_models', { endpoint, apiKey, proxyEnabled, proxyUrl, llmDebugEnabled });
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

/** 更新当前项目书名，并同步 outline.yaml 与 config/theme.yaml */
export async function updateProjectBookTitle(projectPath: string, title: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('update_project_book_title', { projectPath, title });
    } catch (error) {
        console.error('Update project book title error:', error);
        return { success: false, error: String(error) };
    }
}

/** 检查公开更新通道，并由后端按当前平台挑选最合适安装包 */
export async function checkAppUpdate(channelUrl?: string): Promise<AppUpdateInfo | null> {
    try {
        return await invoke<AppUpdateInfo>('check_app_update', { channelUrl });
    } catch (error) {
        console.error('Check app update error:', error);
        return null;
    }
}

/** 获取应用内部默认项目库目录，移动端创建项目时使用 */
export async function getDefaultProjectsDir(): Promise<string | null> {
    try {
        const result = await invoke<GenericResult>('get_default_projects_dir');
        if (!result.success || !result.data) return null;
        return result.data;
    } catch (error) {
        console.error('Get default projects dir error:', error);
        return null;
    }
}

/** 列出应用内部项目库，移动端项目管理页使用 */
export async function listMobileProjects(): Promise<MobileProjectEntry[]> {
    try {
        const result = await invoke<GenericResult>('list_mobile_projects');
        if (!result.success || !result.data) return [];
        return JSON.parse(result.data) as MobileProjectEntry[];
    } catch (error) {
        console.error('List mobile projects error:', error);
        return [];
    }
}

/** 在应用内部项目库创建项目，返回最终项目路径 */
export async function createAiProjectInDefaultDir(folderName: string, themeJson: string): Promise<{ path: string; name: string } | null> {
    try {
        const result = await invoke<GenericResult>('create_ai_project_in_default_dir', {
            folderName,
            themeJson,
        });
        if (!result.success || !result.data) {
            throw new Error(result.error || '创建项目失败');
        }
        return JSON.parse(result.data) as { path: string; name: string };
    } catch (error) {
        console.error('Create AI project in default dir error:', error);
        throw error;
    }
}

/** 导出项目 zip 备份。移动端不传目标路径时由后端写入系统下载目录或应用备份目录 */
export async function exportMobileProjectBackup(projectPath: string, targetFilePath?: string): Promise<ProjectBackupResult | null> {
    try {
        const result = await invoke<GenericResult>('export_mobile_project_backup', {
            projectPath,
            targetFilePath,
        });
        if (!result.success || !result.data) {
            throw new Error(result.error || '导出备份失败');
        }
        return JSON.parse(result.data) as ProjectBackupResult;
    } catch (error) {
        console.error('Export mobile project backup error:', error);
        throw error;
    }
}

/** 从 zip 备份导入项目到应用内部项目库 */
export async function importMobileProjectBackup(backupFilePath: string): Promise<ProjectBackupResult | null> {
    try {
        const result = await invoke<GenericResult>('import_mobile_project_backup', {
            backupFilePath,
        });
        if (!result.success || !result.data) {
            throw new Error(result.error || '导入备份失败');
        }
        return JSON.parse(result.data) as ProjectBackupResult;
    } catch (error) {
        console.error('Import mobile project backup error:', error);
        throw error;
    }
}

// ---- 以下为新增的配置管理与章节读写接口 ----

export interface GenericResult {
    success: boolean;
    data?: string;
    error?: string;
}

export interface ChapterVersionedResult extends GenericResult {
    revision?: string;
}

export interface ChapterEntry {
    filename: string;
    title: string;
    volume: string;
}

export interface ChapterContextPreview {
    context_pack_version: number;
    schema?: string;
    current_chapter?: Record<string, unknown>;
    project_bible?: Record<string, unknown>;
    chapter_contract?: {
        volume_title?: string;
        chapter_title?: string;
        chapter_id?: string;
        chapter_filename?: string;
        chapter_index?: number;
        target_words?: number;
        scene_function?: string;
        emotional_target?: string;
        required_beats?: string[];
        forbidden_moves?: string[];
        ending_hook?: string;
        outline_status?: Record<string, unknown>;
    };
    opening_bridge?: {
        available?: boolean;
        gap?: string;
        continuity_mode?: string;
        continuity_rule?: string;
        must_continue_from?: string;
        previous_tail_excerpt?: string;
        recent_tail_beats?: string[];
        last_moment?: string;
        must_not_repeat?: string[];
        recommended_opening_moves?: string[];
        forbidden_opening_moves?: string[];
        opening_success_criteria?: string[];
        source?: Record<string, unknown>;
    };
    continuity_facts?: Array<Record<string, unknown>>;
    context_gaps?: Array<Record<string, unknown>>;
    knowledge_conflicts?: Array<Record<string, unknown>>;
    style_directives?: {
        status?: string;
        executable_rules?: string[];
        banned_phrases?: string[];
        pacing_suggestions?: string[];
        emotion_progression_methods?: string[];
        source_skill_entries?: Array<Record<string, unknown>>;
    };
    source_refs?: Record<string, unknown>;
    budget?: {
        estimated_chars?: number;
        estimated_tokens?: number;
        context_window_hint_tokens?: number;
        output_reserve_tokens?: number;
        safety_reserve_tokens?: number;
        input_budget_tokens?: number;
        max_output_tokens?: number;
        previous_content_budget_chars?: number;
        previous_source_chars?: number;
        previous_included_chars?: number;
        summary_budget_chars?: number;
        summary_included_chars?: number;
        summary_item_chars?: number;
        summary_limit?: number;
        input_budget_usage_ratio?: number;
        usage_ratio?: number;
        truncation_risk?: boolean;
        long_context?: boolean;
        hash?: string;
    };
    previous_chapters?: Array<Record<string, unknown>>;
    characters?: Array<Record<string, unknown>>;
    character_knowledge?: Record<string, Array<{
        fact: string;
        source_ref: string;
        evidence?: string | null;
        volume?: string | null;
        filename?: string | null;
        line_start?: number | null;
        line_end?: number | null;
    }>>;
    relationships?: Array<Record<string, unknown>>;
    active_plot_threads?: Array<Record<string, unknown>>;
    closed_plot_threads?: Array<Record<string, unknown>>;
    timelines?: Array<Record<string, unknown>>;
}

export type QualityStatus = 'pass' | 'warning' | 'blocked';
export type QualitySeverity = 'warning' | 'blocked';

export interface QualityIssue {
    code: string;
    severity: QualitySeverity;
    message: string;
    evidence?: string;
    suggested_action?: string;
}

export interface QualityMetrics {
    char_count: number;
    non_whitespace_chars: number;
    paragraph_count: number;
    story_tag_state: string;
    repeated_paragraphs: number;
    repeated_phrases: number;
    engineering_leak_count: number;
    markdown_leak_count: number;
    target_words?: number;
    required_beats_total: number;
    required_beats_missing: number;
    opening_bridge_checked: boolean;
    character_state_conflicts: number;
    plot_thread_regressions: number;
    timeline_order_anomalies: number;
    custom_forbidden_hits: number;
    garbled_text_hits: number;
    replacement_char_count: number;
    suspicious_control_chars: number;
}

export interface QualityReport {
    version: number;
    status: QualityStatus;
    issues: QualityIssue[];
    metrics: QualityMetrics;
    suggested_actions: string[];
    story_text?: string;
}

export interface AiQualityReviewIssue {
    code: string;
    severity: QualitySeverity;
    message: string;
    evidence?: string;
    suggested_action?: string;
}

export interface AiRequiredBeatCoverage {
    beat: string;
    covered: boolean;
    evidence?: string;
    comment?: string;
}

export interface AiRequiredBeatReview {
    total: number;
    covered: number;
    missing: string[];
    coverage: AiRequiredBeatCoverage[];
}

export interface AiQualityReviewReport {
    version: number;
    status: QualityStatus;
    score: number;
    summary: string;
    issues: AiQualityReviewIssue[];
    strengths: string[];
    suggested_actions: string[];
    required_beat_review: AiRequiredBeatReview;
}

export interface QualityContext {
    opening_bridge_excerpt?: string;
    required_beats?: string[];
    character_states?: Array<Record<string, unknown>>;
    plot_threads?: Array<Record<string, unknown>>;
    timelines?: Array<Record<string, unknown>>;
    rule_config?: QualityRuleConfig;
}

export interface QualityRuleConfig {
    ai_flavor_check_enabled?: boolean;
    ai_flavor_terms?: string[];
    forbidden_terms?: string[];
    blocked_rule_codes?: string[];
    warning_rule_codes?: string[];
    min_target_ratio?: number;
    short_output_block_chars?: number;
    short_output_warn_chars?: number;
}

export interface StateDeltaCandidate {
    category: string;
    name: string;
    change_type: string;
    summary: string;
    before?: string;
    after?: string;
    source_chapter: string;
    known_by?: string[];
    evidence: string;
    confidence: number;
    validation_status: 'valid' | 'warning' | 'blocked';
    validation_issues: Array<{
        code: string;
        severity: 'warning' | 'blocked';
        message: string;
    }>;
}

export interface StateDeltaReport {
    version: number;
    chapter_ref: string;
    content_hash?: string;
    candidates: StateDeltaCandidate[];
    warnings: string[];
    blocked_count: number;
    warning_count: number;
    valid_count: number;
    raw_model_text: string;
}

export interface StateDeltaApplyReport {
    version: number;
    chapter_ref: string;
    content_hash?: string;
    requested_count: number;
    applied_count: number;
    skipped_count: number;
    created_count: number;
    updated_count: number;
    warning_applied_count: number;
    blocked_count: number;
    character_state_count?: number;
    character_state_error?: string;
    summary_count?: number;
    summary_error?: string;
    applied: Array<{
        candidate_index: number;
        category: string;
        name: string;
        action: string;
        entry_id?: string;
        message: string;
    }>;
    skipped: Array<{
        candidate_index: number;
        category: string;
        name: string;
        action: string;
        entry_id?: string;
        message: string;
    }>;
}

export interface StateDeltaSyncStatus {
    version: number;
    chapter_ref: string;
    status: 'none' | 'synced' | 'stale';
    current_hash: string;
    recorded_hash?: string;
    applied_at?: string;
    applied_count: number;
    message: string;
}

export interface StateDeltaRollbackReport {
    version: number;
    chapter_ref: string;
    removed_knowledge_entries: number;
    updated_knowledge_entries: number;
    removed_character_states: number;
    removed_summaries: number;
    removed_sync_records: number;
    warnings: string[];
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

export async function readChapterVersioned(projectPath: string, volume: string, filename: string): Promise<ChapterVersionedResult> {
    try {
        return await invoke<ChapterVersionedResult>('read_chapter_versioned', { projectPath, volume, filename });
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

export async function saveChapterVersioned(projectPath: string, volume: string, filename: string, content: string, expectedRevision: string, chapterId?: string): Promise<ChapterVersionedResult> {
    try {
        return await invoke<ChapterVersionedResult>('save_chapter_versioned', {
            projectPath,
            volume,
            filename,
            content,
            expectedRevision,
            chapterId,
        });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 预览当前章节写作上下文包，不调用模型 */
export async function previewChapterContext(
    projectPath: string,
    volumeTitle?: string,
    volumeFolder?: string,
    chapterTitle?: string,
    chapterId?: string,
    chapterFilename?: string,
    chapterIndex?: number,
    involvedCharacters?: string[],
    llmLongContextEnabled?: boolean,
    maxOutputTokens?: number,
    activeSkillIds?: string[]
): Promise<ChapterContextPreview | null> {
    try {
        const result = await invoke<GenericResult>('preview_chapter_context', {
            projectPath,
            volumeTitle,
            volumeFolder,
            chapterTitle,
            chapterId,
            chapterFilename,
            chapterIndex,
            involvedCharacters,
            llmLongContextEnabled,
            maxOutputTokens,
            activeSkillIds,
        });
        if (!result.success || !result.data) return null;
        return JSON.parse(result.data) as ChapterContextPreview;
    } catch (error) {
        console.error('Preview chapter context error:', error);
        return null;
    }
}

/** 检查写作输出是否存在截断、空白、复读或工程提示泄漏 */
export async function checkWriteQuality(
    content: string,
    rawContent?: string,
    targetWords?: number,
    expectStoryTags?: boolean,
    finishReason?: string,
    qualityContext?: QualityContext
): Promise<QualityReport | null> {
    try {
        const result = await invoke<GenericResult>('check_write_quality', {
            content,
            rawContent,
            targetWords,
            expectStoryTags,
            finishReason,
            qualityContext,
        });
        if (!result.success || !result.data) return null;
        return JSON.parse(result.data) as QualityReport;
    } catch (error) {
        console.error('Check write quality error:', error);
        return null;
    }
}

/** 调用当前模型对章节做语义/文学层面的 AI 复检 */
export async function aiReviewWriteQuality(
    projectPath: string | null | undefined,
    endpoint: string,
    apiKey: string,
    model: string,
    content: string,
    localReport: QualityReport,
    qualityContext?: QualityContext,
    proxyEnabled?: boolean,
    proxyUrl?: string,
    llmDebugEnabled?: boolean,
    maxTokens?: number
): Promise<AiQualityReviewReport | null> {
    try {
        const result = await invoke<GenericResult>('ai_review_write_quality', {
            projectPath,
            endpoint,
            apiKey,
            model,
            content,
            localReport,
            qualityContext,
            proxyEnabled,
            proxyUrl,
            llmDebugEnabled,
            maxTokens,
        });
        if (!result.success || !result.data) {
            console.error('AI quality review error:', result.error);
            return null;
        }
        return JSON.parse(result.data) as AiQualityReviewReport;
    } catch (error) {
        console.error('AI quality review error:', error);
        return null;
    }
}

/** 预览章节写后状态变化候选，不写入长期记忆 */
export async function previewStateDelta(
    projectPath: string,
    content: string,
    volumeTitle: string,
    chapterTitle: string,
    endpoint: string,
    apiKey: string,
    model: string,
    proxyEnabled?: boolean,
    proxyUrl?: string,
    llmDebugEnabled?: boolean,
    maxTokens?: number
): Promise<StateDeltaReport | null> {
    try {
        const result = await invoke<GenericResult>('preview_state_delta', {
            projectPath,
            content,
            volumeTitle,
            chapterTitle,
            endpoint,
            apiKey,
            model,
            proxyEnabled,
            proxyUrl,
            llmDebugEnabled,
            maxTokens,
        });
        if (!result.success || !result.data) return null;
        return JSON.parse(result.data) as StateDeltaReport;
    } catch (error) {
        console.error('Preview state delta error:', error);
        return null;
    }
}

/** 将用户确认的状态变化候选写入长期记忆 */
export async function applyStateDelta(
    projectPath: string,
    report: StateDeltaReport,
    selectedIndices: number[]
): Promise<StateDeltaApplyReport | null> {
    try {
        const result = await invoke<GenericResult>('apply_state_delta', {
            projectPath,
            reportJson: JSON.stringify(report),
            selectedIndices,
        });
        if (!result.data) {
            if (!result.success) throw new Error(result.error || '状态变化写入失败');
            return null;
        }
        const parsed = JSON.parse(result.data) as StateDeltaApplyReport;
        if (!result.success && !parsed) {
            throw new Error(result.error || '状态变化写入失败');
        }
        return parsed;
    } catch (error) {
        console.error('Apply state delta error:', error);
        throw error;
    }
}

export async function checkStateDeltaSync(
    projectPath: string,
    volumeTitle: string,
    chapterTitle: string,
    content: string
): Promise<StateDeltaSyncStatus | null> {
    try {
        const result = await invoke<GenericResult>('check_state_delta_sync', {
            projectPath,
            volumeTitle,
            chapterTitle,
            content,
        });
        if (!result.success || !result.data) return null;
        return JSON.parse(result.data) as StateDeltaSyncStatus;
    } catch (error) {
        console.error('Check state delta sync error:', error);
        return null;
    }
}

export async function rollbackStateDeltaForChapter(
    projectPath: string,
    volumeTitle: string,
    chapterTitle: string
): Promise<StateDeltaRollbackReport | null> {
    try {
        const result = await invoke<GenericResult>('rollback_state_delta_for_chapter', {
            projectPath,
            volumeTitle,
            chapterTitle,
        });
        if (!result.data) {
            if (!result.success) throw new Error(result.error || '状态回滚失败');
            return null;
        }
        return JSON.parse(result.data) as StateDeltaRollbackReport;
    } catch (error) {
        console.error('Rollback state delta error:', error);
        throw error;
    }
}

/** 导出整个项目为TXT文件 */
export async function buildProjectTxt(projectPath: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('build_project_txt', { projectPath });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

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
    source_refs: unknown[];
    confidence: number;
    status: 'confirmed' | 'candidate' | 'conflicted' | string;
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

// ---- 写作技能相关接口 ----

export interface SourceNovel {
    id: string;
    title: string;
    author: string;
    total_chapters: number;
    imported_at: string;
}

export interface AnalysisDimension {
    id: string;
    name: string;
    prompt_template: string;
    weight: number;
}

export interface AnalysisConfig {
    schema_version: number;
    analysis_mode: AnalysisMode;
    batch_size: number;
    max_parallel_workers: number;
    analysis_dimensions: AnalysisDimension[];
}

export type AnalysisMode = 'coherent_serial' | 'fast_parallel';

export interface SkillMeta {
    id: string;
    name: string;
    description: string;
    source_novels: SourceNovel[];
    created_at: string;
    updated_at: string;
    status: string;
    analysis_config: AnalysisConfig;
    dimensions: string[];
    tags: string[];
    capability_scores: Record<string, number>;
}

export interface ProjectStyleSkillResult {
    skill: SkillMeta;
    created: boolean;
}

export interface ProjectStyleSampleResult {
    skill: SkillMeta;
    entry?: SkillKBEntry;
    created: boolean;
    skipped: boolean;
    reason: string;
    similarity?: number;
}

export interface ExemplaryPassage {
    text: string;
    chapter: number;
    context: string;
    technique_notes: string;
}

export interface SkillKBEntry {
    id: string;
    category: string;
    name: string;
    description: string;
    exemplary_passages: ExemplaryPassage[];
    source_novel_id: string;
    source_chapters: number[];
    dimension: string;
    applicable_scenes: string[];
    execution_instruction_template: string;
    tags: string[];
    quality_score: number;
    created_at: string;
}

export interface SkillIndex {
    id: string;
    index_type: string;
    name: string;
    description: string;
    entry_ids: string[];
    auto_tags: string[];
    query_terms: string[];
    generated: boolean;
    updated_at: string;
}

export interface ImportResult {
    success: boolean;
    novel_id: string;
    total_chapters: number;
    first_chapter_title: string;
    last_chapter_title: string;
    boundary_table: ChapterBoundaryTable;
    error?: string;
}

export interface ChapterBoundaryTable {
    schema_version: number;
    novel_id: string;
    source_file: string;
    status: 'detected' | 'confirmed' | string;
    detection_method: string;
    confidence: number;
    total_chapters: number;
    total_chars: number;
    chapters: ChapterBoundary[];
    created_at: string;
    updated_at: string;
}

export interface ChapterBoundary {
    chapter_id: string;
    filename: string;
    chapter_index: number;
    title: string;
    char_count: number;
    start_offset: number;
    end_offset: number;
    confidence: number;
    content_hash: string;
}

export interface AnalysisProgress {
    analysis_mode: AnalysisMode;
    stage_statuses: AnalysisStageStatus[];
    total_tasks: number;
    completed_tasks: number;
    failed_tasks: number;
    current_workers: { id: number; dimension: string; batch_range: string; status: string; generated_chars: number; retry_count: number; error_message: string }[];
    discovered_techniques: number;
    latest_technique: string;
    phase: string;
    phase_detail: string;
}

export interface AnalysisStageStatus {
    id: string;
    name: string;
    status: 'pending' | 'running' | 'done' | 'skipped' | 'error' | string;
    detail: string;
    artifact_path: string;
}

export interface AnalysisArtifactFile {
    name: string;
    path: string;
    size_bytes: number;
}

export interface AnalysisArtifactPreview {
    path: string;
    kind: 'file' | 'directory' | string;
    exists: boolean;
    size_bytes?: number;
    truncated: boolean;
    content?: string;
    files: AnalysisArtifactFile[];
}

/** 列出所有技能 */
export async function listSkills(): Promise<SkillMeta[]> {
    try {
        return await invoke<SkillMeta[]>('list_skills');
    } catch (error) {
        console.error('List skills error:', error);
        return [];
    }
}

/** 获取单个技能 */
export async function getSkill(skillId: string): Promise<SkillMeta | null> {
    try {
        return await invoke<SkillMeta>('get_skill', { skillId });
    } catch (error) {
        console.error('Get skill error:', error);
        return null;
    }
}

/** 创建新技能 */
export async function createSkill(name: string, description: string, tags?: string[]): Promise<SkillMeta | null> {
    try {
        return await invoke<SkillMeta>('create_skill', { name, description, tags });
    } catch (error) {
        console.error('Create skill error:', error);
        return null;
    }
}

/** 更新技能元数据 */
export async function updateSkill(skillId: string, name?: string, description?: string, tags?: string[]): Promise<SkillMeta | null> {
    try {
        return await invoke<SkillMeta>('update_skill', { skillId, name, description, tags });
    } catch (error) {
        console.error('Update skill error:', error);
        return null;
    }
}

/** 确保当前项目存在独立风格 skill */
export async function ensureProjectStyleSkill(projectPath: string, projectTitle?: string): Promise<ProjectStyleSkillResult | null> {
    try {
        return await invoke<ProjectStyleSkillResult>('ensure_project_style_skill', { projectPath, projectTitle });
    } catch (error) {
        console.error('Ensure project style skill error:', error);
        return null;
    }
}

/** 将已保存章节沉淀为本项目风格 skill 样本 */
export async function appendProjectStyleSample(
    projectPath: string,
    projectTitle: string | undefined,
    chapterTitle: string,
    chapterIndex: number | undefined,
    content: string
): Promise<ProjectStyleSampleResult | null> {
    try {
        return await invoke<ProjectStyleSampleResult>('append_project_style_sample', {
            projectPath,
            projectTitle,
            chapterTitle,
            chapterIndex,
            content,
        });
    } catch (error) {
        console.error('Append project style sample error:', error);
        return null;
    }
}

/** 删除技能 */
export async function deleteSkill(skillId: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('delete_skill', { skillId });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 预览小说章节解析 */
export async function previewNovelChapters(filePath: string, chapterPattern?: string): Promise<Record<string, unknown> | null> {
    try {
        return await invoke<Record<string, unknown>>('preview_novel_chapters', { filePath, chapterPattern });
    } catch (error) {
        console.error('Preview novel chapters error:', error);
        return null;
    }
}

/** 从已读取的小说文本预览章节解析，主要用于 Android content:// 文件 */
export async function previewNovelTextChapters(sourceFile: string, content: string, chapterPattern?: string): Promise<Record<string, unknown> | null> {
    try {
        return await invoke<Record<string, unknown>>('preview_novel_text_chapters', { sourceFile, content, chapterPattern });
    } catch (error) {
        console.error('Preview novel text chapters error:', error);
        return null;
    }
}

/** 导入小说到技能 */
export async function importNovelToSkill(
    skillId: string,
    filePath: string,
    title: string,
    author: string,
    chapterPattern?: string
): Promise<ImportResult> {
    try {
        return await invoke<ImportResult>('import_novel_to_skill', { skillId, filePath, title, author, chapterPattern });
    } catch (error) {
        return { success: false, novel_id: '', total_chapters: 0, first_chapter_title: '', last_chapter_title: '', boundary_table: { schema_version: 1, novel_id: '', source_file: '', status: 'detected', detection_method: '', confidence: 0, total_chapters: 0, total_chars: 0, chapters: [], created_at: '', updated_at: '' }, error: String(error) };
    }
}

/** 从已读取的小说文本导入技能，主要用于 Android content:// 文件 */
export async function importNovelTextToSkill(
    skillId: string,
    sourceFile: string,
    content: string,
    title: string,
    author: string,
    chapterPattern?: string
): Promise<ImportResult> {
    try {
        return await invoke<ImportResult>('import_novel_text_to_skill', { skillId, sourceFile, content, title, author, chapterPattern });
    } catch (error) {
        return { success: false, novel_id: '', total_chapters: 0, first_chapter_title: '', last_chapter_title: '', boundary_table: { schema_version: 1, novel_id: '', source_file: '', status: 'detected', detection_method: '', confidence: 0, total_chapters: 0, total_chars: 0, chapters: [], created_at: '', updated_at: '' }, error: String(error) };
    }
}

/** 启动技能分析 */
export async function startSkillAnalysis(
    skillId: string,
    novelId: string,
    endpoint: string,
    apiKey: string,
    model: string,
    batchSize?: number,
    maxWorkers?: number,
    dimensions?: string[],
    analysisMode?: AnalysisMode,
    contextLength?: number,
    proxyEnabled?: boolean,
    proxyUrl?: string,
    maxTokens?: number,
    longContextEnabled?: boolean
): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('start_skill_analysis', { skillId, novelId, batchSize, maxWorkers, dimensions, analysisMode, endpoint, apiKey, model, contextLength, proxyEnabled, proxyUrl, maxTokens, longContextEnabled });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

export interface ModelContextInfo {
    context: number;
    output: number;
    model_name: string;
    model_id: string;
    provider: string;
}

/** 查询模型上下文窗口信息 (from models.dev) */
export async function queryModelContext(
    model: string,
    proxyEnabled?: boolean,
    proxyUrl?: string
): Promise<ModelContextInfo | null> {
    try {
        return await invoke<ModelContextInfo>('query_model_context', { model, proxyEnabled, proxyUrl });
    } catch (error) {
        console.error('Query model context error:', error);
        return null;
    }
}

/** 获取分析进度 */
export async function getAnalysisProgress(skillId: string): Promise<AnalysisProgress> {
    try {
        return await invoke<AnalysisProgress>('get_analysis_progress', { skillId });
    } catch (error) {
        return { analysis_mode: 'coherent_serial', stage_statuses: [], total_tasks: 0, completed_tasks: 0, failed_tasks: 0, current_workers: [], discovered_techniques: 0, latest_technique: '', phase: 'idle', phase_detail: '' };
    }
}

/** 取消分析 */
export async function cancelSkillAnalysis(skillId: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('cancel_skill_analysis', { skillId });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 预览技能分析阶段产物 */
export async function previewSkillAnalysisArtifact(skillId: string, artifactPath: string): Promise<AnalysisArtifactPreview | null> {
    try {
        const result = await invoke<GenericResult>('preview_skill_analysis_artifact', { skillId, artifactPath });
        if (!result.success || !result.data) return null;
        return JSON.parse(result.data) as AnalysisArtifactPreview;
    } catch (error) {
        console.error('Preview skill artifact error:', error);
        return null;
    }
}

/** 列出技能KB条目 */
export async function listSkillKBEntries(skillId: string, category?: string): Promise<SkillKBEntry[]> {
    try {
        return await invoke<SkillKBEntry[]>('list_skill_kb_entries', { skillId, category });
    } catch (error) {
        console.error('List skill KB entries error:', error);
        return [];
    }
}

/** 搜索技能KB */
export async function searchSkillKB(skillId: string, query: string, category?: string): Promise<SkillKBEntry[]> {
    try {
        return await invoke<SkillKBEntry[]>('search_skill_kb', { skillId, query, category });
    } catch (error) {
        console.error('Search skill KB error:', error);
        return [];
    }
}

/** 新增技能KB条目 */
export async function addSkillKBEntry(
    skillId: string,
    category: string,
    name: string,
    description: string,
    dimension: string,
    tags?: string[]
): Promise<SkillKBEntry | null> {
    try {
        return await invoke<SkillKBEntry>('add_skill_kb_entry', { skillId, category, name, description, dimension, tags });
    } catch (error) {
        console.error('Add skill KB entry error:', error);
        return null;
    }
}

/** 更新技能KB条目 */
export async function updateSkillKBEntry(
    skillId: string,
    entryId: string,
    category: string,
    name?: string,
    description?: string,
    tags?: string[],
    qualityScore?: number
): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('update_skill_kb_entry', { skillId, entryId, category, name, description, tags, qualityScore });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 删除技能KB条目 */
export async function deleteSkillKBEntry(skillId: string, entryId: string, category: string): Promise<GenericResult> {
    try {
        return await invoke<GenericResult>('delete_skill_kb_entry', { skillId, entryId, category });
    } catch (error) {
        return { success: false, error: String(error) };
    }
}

/** 列出技能索引 */
export async function listSkillIndexes(skillId: string): Promise<SkillIndex[]> {
    try {
        return await invoke<SkillIndex[]>('list_skill_indexes', { skillId });
    } catch (error) {
        console.error('List skill indexes error:', error);
        return [];
    }
}

/** 创建技能索引 */
export async function createSkillIndex(
    skillId: string,
    name: string,
    description: string,
    entryIds: string[],
    autoTags?: string[]
): Promise<SkillIndex | null> {
    try {
        return await invoke<SkillIndex>('create_skill_index', { skillId, name, description, entryIds, autoTags });
    } catch (error) {
        console.error('Create skill index error:', error);
        return null;
    }
}

/** 查询技能索引 */
export async function querySkillIndex(skillId: string, indexId: string): Promise<SkillKBEntry[]> {
    try {
        return await invoke<SkillKBEntry[]>('query_skill_index', { skillId, indexId });
    } catch (error) {
        console.error('Query skill index error:', error);
        return [];
    }
}
