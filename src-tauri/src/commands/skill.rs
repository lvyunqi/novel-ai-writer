use chrono::Local;
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::Emitter;
use tokio::sync::Mutex;
use uuid::Uuid;

use tauri::Manager;

use super::common::GenericResult;
use super::llm_shared::{
    build_chat_completion_body, build_http_client, normalize_chat_url, LlmProxyConfig,
    StreamingUtf8Decoder, DEFAULT_LLM_MAX_TOKENS,
};
use super::story_scope::StoryScope;

// ============================================================
// Data Models
// ============================================================

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SkillMeta {
    pub id: String,
    pub name: String,
    pub description: String,
    pub source_novels: Vec<SourceNovel>,
    pub created_at: String,
    pub updated_at: String,
    pub status: String, // "draft" | "analyzing" | "ready" | "error"
    pub analysis_config: AnalysisConfig,
    pub dimensions: Vec<String>,
    pub tags: Vec<String>,
    pub capability_scores: HashMap<String, f64>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ProjectStyleSkillResult {
    pub skill: SkillMeta,
    pub created: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ProjectStyleSampleResult {
    pub skill: SkillMeta,
    pub entry: Option<SkillKBEntry>,
    pub created: bool,
    pub skipped: bool,
    pub reason: String,
    pub similarity: Option<f64>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SourceNovel {
    pub id: String,
    pub title: String,
    pub author: String,
    pub total_chapters: usize,
    pub imported_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisConfig {
    #[serde(default = "default_analysis_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_analysis_mode")]
    pub analysis_mode: String,
    pub batch_size: usize,
    pub max_parallel_workers: usize,
    pub analysis_dimensions: Vec<AnalysisDimension>,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            schema_version: default_analysis_schema_version(),
            analysis_mode: default_analysis_mode(),
            batch_size: 1,
            max_parallel_workers: 1,
            analysis_dimensions: default_dimensions(),
        }
    }
}

const ANALYSIS_MODE_COHERENT_SERIAL: &str = "coherent_serial";
const ANALYSIS_MODE_FAST_PARALLEL: &str = "fast_parallel";
const SKILL_LONG_CONTEXT_HINT_TOKENS: usize = 1_000_000;
const SKILL_DEFAULT_CONTEXT_TOKENS: usize = 128_000;
const SKILL_MIN_INPUT_BUDGET_TOKENS: usize = 8_000;
const SKILL_PROMPT_BASE_RESERVED_TOKENS: usize = 24_000;
const SKILL_PROMPT_PER_DIMENSION_TOKENS: usize = 2_000;
const SKILL_MIN_SAFETY_MARGIN_TOKENS: usize = 16_000;
const SKILL_SAFETY_MARGIN_RATIO: f64 = 0.20;
const SKILL_AUTO_MAX_CHAPTERS_PER_BATCH: usize = 10_000;

fn default_analysis_schema_version() -> u32 {
    2
}

fn default_analysis_mode() -> String {
    ANALYSIS_MODE_COHERENT_SERIAL.into()
}

fn normalize_analysis_mode(mode: Option<&str>) -> String {
    match mode.unwrap_or(ANALYSIS_MODE_COHERENT_SERIAL).trim() {
        ANALYSIS_MODE_FAST_PARALLEL => ANALYSIS_MODE_FAST_PARALLEL.into(),
        _ => ANALYSIS_MODE_COHERENT_SERIAL.into(),
    }
}

fn default_skill_index_type() -> String {
    "custom".into()
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisDimension {
    pub id: String,
    pub name: String,
    pub prompt_template: String,
    pub weight: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SkillKBEntry {
    pub id: String,
    pub category: String,
    pub name: String,
    pub description: String,
    pub exemplary_passages: Vec<ExemplaryPassage>,
    pub source_novel_id: String,
    pub source_chapters: Vec<usize>,
    pub dimension: String,
    #[serde(default)]
    pub applicable_scenes: Vec<String>,
    #[serde(default)]
    pub execution_instruction_template: String,
    pub tags: Vec<String>,
    pub quality_score: f64,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ExemplaryPassage {
    pub text: String,
    pub chapter: usize,
    pub context: String,
    pub technique_notes: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SkillIndex {
    pub id: String,
    #[serde(default = "default_skill_index_type")]
    pub index_type: String,
    pub name: String,
    pub description: String,
    pub entry_ids: Vec<String>,
    pub auto_tags: Vec<String>,
    #[serde(default)]
    pub query_terms: Vec<String>,
    #[serde(default)]
    pub generated: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SkillSummaryModule {
    pub title: String,
    pub principles: Vec<String>,
    pub execution_rules: Vec<String>,
    pub source_chapters: Vec<usize>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct SkillMicroExample {
    pub text: String,
    pub technique: String,
    pub transfer_rule: String,
    pub source_chapter: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SkillSummary {
    #[serde(default)]
    pub schema_version: u32,
    pub overall_style: String,
    pub core_characteristics: Vec<String>,
    pub strengths: Vec<String>,
    pub suitable_genres: Vec<String>,
    #[serde(default)]
    pub style_portrait: Vec<String>,
    #[serde(default)]
    pub pacing_model: Vec<String>,
    #[serde(default)]
    pub emotion_modules: Vec<SkillSummaryModule>,
    #[serde(default)]
    pub character_methods: Vec<SkillSummaryModule>,
    #[serde(default)]
    pub dialogue_methods: Vec<SkillSummaryModule>,
    #[serde(default)]
    pub ending_hook_model: Vec<String>,
    #[serde(default)]
    pub banned_writing_patterns: Vec<String>,
    #[serde(default)]
    pub sentence_rhythm: Vec<String>,
    #[serde(default)]
    pub paragraph_texture: Vec<String>,
    #[serde(default)]
    pub punctuation_habits: Vec<String>,
    #[serde(default)]
    pub diction_lexicon: Vec<String>,
    #[serde(default)]
    pub imagery_motifs: Vec<String>,
    #[serde(default)]
    pub narrative_distance: Vec<String>,
    #[serde(default)]
    pub dialogue_fingerprint: Vec<String>,
    #[serde(default)]
    pub scene_entry_exit: Vec<String>,
    #[serde(default)]
    pub transition_formulas: Vec<String>,
    #[serde(default)]
    pub prose_do_rules: Vec<String>,
    #[serde(default)]
    pub prose_avoid_rules: Vec<String>,
    #[serde(default)]
    pub micro_examples: Vec<SkillMicroExample>,
}

impl Default for SkillSummary {
    fn default() -> Self {
        Self {
            schema_version: 3,
            overall_style: String::new(),
            core_characteristics: Vec::new(),
            strengths: Vec::new(),
            suitable_genres: Vec::new(),
            style_portrait: Vec::new(),
            pacing_model: Vec::new(),
            emotion_modules: Vec::new(),
            character_methods: Vec::new(),
            dialogue_methods: Vec::new(),
            ending_hook_model: Vec::new(),
            banned_writing_patterns: Vec::new(),
            sentence_rhythm: Vec::new(),
            paragraph_texture: Vec::new(),
            punctuation_habits: Vec::new(),
            diction_lexicon: Vec::new(),
            imagery_motifs: Vec::new(),
            narrative_distance: Vec::new(),
            dialogue_fingerprint: Vec::new(),
            scene_entry_exit: Vec::new(),
            transition_formulas: Vec::new(),
            prose_do_rules: Vec::new(),
            prose_avoid_rules: Vec::new(),
            micro_examples: Vec::new(),
        }
    }
}

// ============================================================
// Import result
// ============================================================

#[derive(Serialize, Deserialize, Debug)]
pub struct ImportResult {
    pub success: bool,
    pub novel_id: String,
    pub total_chapters: usize,
    pub first_chapter_title: String,
    pub last_chapter_title: String,
    pub boundary_table: ChapterBoundaryTable,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ChapterBoundaryTable {
    pub schema_version: u32,
    pub novel_id: String,
    pub source_file: String,
    pub status: String, // "detected" | "confirmed"
    pub detection_method: String,
    pub confidence: f64,
    pub total_chapters: usize,
    pub total_chars: usize,
    pub chapters: Vec<ChapterBoundary>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct ChapterBoundary {
    pub chapter_id: String,
    pub filename: String,
    pub chapter_index: usize,
    pub title: String,
    pub char_count: usize,
    pub start_offset: usize,
    pub end_offset: usize,
    pub confidence: f64,
    pub content_hash: String,
}

// ============================================================
// Analysis state (shared between workers)
// ============================================================

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisProgress {
    pub analysis_mode: String,
    pub stage_statuses: Vec<AnalysisStageStatus>,
    pub total_tasks: usize,
    pub completed_tasks: usize,
    pub failed_tasks: usize,
    pub current_workers: Vec<WorkerStatus>,
    pub discovered_techniques: usize,
    pub latest_technique: String,
    pub phase: String, // "analyzing" | "synthesizing" | "summarizing" | "done" | "error" | "cancelled"
    pub phase_detail: String, // extra info about current phase
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisStageStatus {
    pub id: String,
    pub name: String,
    pub status: String, // "pending" | "running" | "done" | "skipped" | "error"
    pub detail: String,
    pub artifact_path: String,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisArtifactFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AnalysisArtifactPreview {
    pub path: String,
    pub kind: String,
    pub exists: bool,
    pub size_bytes: Option<u64>,
    pub truncated: bool,
    pub content: Option<String>,
    pub files: Vec<AnalysisArtifactFile>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct WorkerStatus {
    pub id: usize,
    pub dimension: String,
    pub batch_range: String,
    pub status: String, // "idle" | "analyzing" | "retrying" | "done" | "error"
    pub generated_chars: usize, // streaming output char count
    pub retry_count: usize, // current retry attempt (0 = first try)
    pub error_message: String, // last error message (empty if no error)
}

struct AnalysisState {
    progress: AnalysisProgress,
    cancelled: Arc<AtomicBool>,
}

#[derive(Clone)]
struct WorkItem {
    batch_index: usize,
    chapter_texts: Vec<(ChapterBoundary, String)>,
    fingerprint: String,
    estimated_text_tokens: usize,
    estimated_total_request_tokens: usize,
    input_budget_tokens: usize,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct BatchAnalysisResult {
    pub batch_index: usize,
    #[serde(default)]
    pub batch_fingerprint: String,
    #[serde(default)]
    pub start_chapter: usize,
    #[serde(default)]
    pub end_chapter: usize,
    #[serde(default)]
    pub chapter_hashes: Vec<String>,
    pub dimension: String,
    pub patterns: Vec<ExtractedPattern>,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct SkillAnalysisBudgetPlan {
    pub schema_version: u32,
    pub novel_id: String,
    pub analysis_mode: String,
    pub long_context_enabled: bool,
    pub context_tokens: usize,
    pub output_tokens: usize,
    pub prompt_reserved_tokens: usize,
    pub safety_margin_tokens: usize,
    pub available_input_tokens: usize,
    pub max_chapters_per_batch: usize,
    pub estimated_total_text_tokens: usize,
    pub batches: Vec<SkillAnalysisBatchPlan>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct SkillAnalysisBatchPlan {
    pub batch_index: usize,
    pub start_chapter: usize,
    pub end_chapter: usize,
    pub chapter_count: usize,
    pub estimated_text_tokens: usize,
    pub estimated_total_request_tokens: usize,
    pub fingerprint: String,
}

#[derive(Debug, Clone)]
struct WorkItemSignature {
    pub batch_index: usize,
    pub fingerprint: String,
    pub chapter_hashes: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct ExtractedPattern {
    pub name: String,
    pub description: String,
    pub exemplary_passages: Vec<ExemplaryPassage>,
    pub source_chapters: Vec<usize>,
    pub frequency: String,
    pub applicable_scenes: Vec<String>,
    pub execution_instruction_template: String,
    pub quality_score: f64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct ThinReadSummary {
    pub schema_version: u32,
    pub novel_id: String,
    pub mainline_overview: String,
    pub initial_characters: Vec<String>,
    pub genre_selling_points: Vec<String>,
    pub emotion_curve_draft: Vec<String>,
    pub style_draft: Vec<String>,
    pub chapter_index: Vec<ThinReadChapterMarker>,
    pub source_chapters: Vec<usize>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct ThinReadChapterMarker {
    pub chapter_index: usize,
    pub title: String,
    pub char_count: usize,
    pub role_hint: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct RollingMemory {
    pub schema_version: u32,
    pub novel_id: String,
    pub processed_chapters: Vec<usize>,
    pub chapter_summaries: Vec<RollingChapterSummary>,
    pub style_observations: Vec<String>,
    pub local_techniques: Vec<String>,
    pub state_changes: Vec<String>,
    pub open_questions: Vec<String>,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct RollingChapterSummary {
    pub chapter_index: usize,
    pub title: String,
    pub source_chapter_id: String,
    pub content_hash: String,
    pub summary: String,
    pub mood: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct RollingUpdate {
    pub chapter_summaries: Vec<RollingChapterSummary>,
    pub style_observations: Vec<String>,
    pub local_techniques: Vec<String>,
    pub state_changes: Vec<String>,
    pub open_questions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RollingUpdateQuality {
    Model,
    DeterministicFallback,
}

// ============================================================
// Storage Helpers
// ============================================================

fn get_skills_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取 app data 目录: {}", e))?;
    let skills_dir = data_dir.join("skills");
    Ok(skills_dir)
}

fn get_skill_dir(app: &tauri::AppHandle, skill_id: &str) -> Result<PathBuf, String> {
    Ok(get_skills_dir(app)?.join(skill_id))
}

fn canonicalize_existing_path(path: &Path, label: &str) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).map_err(|e| format!("{}不存在或无法访问: {}", label, e))
}

fn validate_skill_artifact_path(skill_dir: &Path, artifact_path: &str) -> Result<PathBuf, String> {
    if artifact_path.trim().is_empty() {
        return Err("产物路径为空".into());
    }

    let skill_root = canonicalize_existing_path(skill_dir, "技能目录")?;
    let requested = PathBuf::from(artifact_path);
    let resolved = if requested.is_absolute() {
        requested
    } else {
        skill_root.join(requested)
    };
    let artifact = canonicalize_existing_path(&resolved, "阶段产物")?;

    // 阶段产物预览只能读取当前技能目录下的缓存，避免前端传入任意路径造成文件泄漏。
    if !artifact.starts_with(&skill_root) {
        return Err("阶段产物路径不属于当前技能，已拒绝读取".into());
    }
    Ok(artifact)
}

fn preview_analysis_artifact_file(
    path: &Path,
    limit_chars: usize,
) -> Result<AnalysisArtifactPreview, String> {
    let metadata = std::fs::metadata(path).map_err(|e| format!("读取阶段产物元数据失败: {}", e))?;
    let raw = std::fs::read_to_string(path).map_err(|e| format!("读取阶段产物失败: {}", e))?;
    let total_chars = raw.chars().count();
    let truncated = total_chars > limit_chars;
    let content = if truncated {
        raw.chars().take(limit_chars).collect()
    } else {
        raw
    };

    Ok(AnalysisArtifactPreview {
        path: path.to_string_lossy().to_string(),
        kind: "file".into(),
        exists: true,
        size_bytes: Some(metadata.len()),
        truncated,
        content: Some(content),
        files: Vec::new(),
    })
}

fn preview_analysis_artifact_dir(
    path: &Path,
    limit_files: usize,
) -> Result<AnalysisArtifactPreview, String> {
    let metadata = std::fs::metadata(path).map_err(|e| format!("读取阶段产物目录失败: {}", e))?;
    let mut files = Vec::new();
    let entries = std::fs::read_dir(path).map_err(|e| format!("读取阶段产物目录失败: {}", e))?;

    for entry in entries.flatten() {
        let entry_path = entry.path();
        let Ok(entry_meta) = entry.metadata() else {
            continue;
        };
        files.push(AnalysisArtifactFile {
            name: entry.file_name().to_string_lossy().to_string(),
            path: entry_path.to_string_lossy().to_string(),
            size_bytes: entry_meta.len(),
        });
        if files.len() >= limit_files {
            break;
        }
    }

    files.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(AnalysisArtifactPreview {
        path: path.to_string_lossy().to_string(),
        kind: "directory".into(),
        exists: true,
        size_bytes: Some(metadata.len()),
        truncated: false,
        content: None,
        files,
    })
}

fn read_skill_meta(skill_dir: &Path) -> Result<SkillMeta, String> {
    let path = skill_dir.join("skill.yaml");
    let content =
        std::fs::read_to_string(&path).map_err(|e| format!("读取技能元数据失败: {}", e))?;
    let mut meta: SkillMeta =
        serde_yaml::from_str(&content).map_err(|e| format!("解析技能元数据失败: {}", e))?;
    normalize_skill_meta_analysis_config(&mut meta);
    Ok(meta)
}

fn write_skill_meta(skill_dir: &Path, meta: &SkillMeta) -> Result<(), String> {
    let path = skill_dir.join("skill.yaml");
    let content =
        serde_yaml::to_string(meta).map_err(|e| format!("序列化技能元数据失败: {}", e))?;
    std::fs::write(&path, content).map_err(|e| format!("写入技能元数据失败: {}", e))
}

fn normalize_skill_meta_analysis_config(meta: &mut SkillMeta) {
    meta.analysis_config.schema_version = default_analysis_schema_version();
    meta.analysis_config.analysis_mode =
        normalize_analysis_mode(Some(&meta.analysis_config.analysis_mode));
    if meta.analysis_config.analysis_dimensions.is_empty() {
        meta.analysis_config.analysis_dimensions = default_dimensions();
    }
    if meta.analysis_config.batch_size == 0 {
        meta.analysis_config.batch_size =
            if meta.analysis_config.analysis_mode == ANALYSIS_MODE_FAST_PARALLEL {
                15
            } else {
                1
            };
    }
    if meta.analysis_config.max_parallel_workers == 0 {
        meta.analysis_config.max_parallel_workers =
            if meta.analysis_config.analysis_mode == ANALYSIS_MODE_FAST_PARALLEL {
                3
            } else {
                1
            };
    }
}

fn read_skill_kb(skill_dir: &Path, category: &str) -> Vec<SkillKBEntry> {
    let path = skill_dir
        .join("knowledge")
        .join(format!("{}.yaml", category));
    if !path.exists() {
        return Vec::new();
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    serde_yaml::from_str(&content).unwrap_or_default()
}

fn write_skill_kb(
    skill_dir: &Path,
    category: &str,
    entries: &[SkillKBEntry],
) -> Result<(), String> {
    let kb_dir = skill_dir.join("knowledge");
    std::fs::create_dir_all(&kb_dir).map_err(|e| format!("创建knowledge目录失败: {}", e))?;
    let path = kb_dir.join(format!("{}.yaml", category));
    let content = serde_yaml::to_string(entries).map_err(|e| format!("序列化KB失败: {}", e))?;
    std::fs::write(&path, content).map_err(|e| format!("写入KB失败: {}", e))
}

fn read_skill_indexes(skill_dir: &Path) -> Vec<SkillIndex> {
    let path = skill_dir.join("indexes.yaml");
    if !path.exists() {
        return Vec::new();
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    serde_yaml::from_str(&content).unwrap_or_default()
}

fn write_skill_indexes(skill_dir: &Path, indexes: &[SkillIndex]) -> Result<(), String> {
    let path = skill_dir.join("indexes.yaml");
    let content = serde_yaml::to_string(indexes).map_err(|e| format!("序列化索引失败: {}", e))?;
    std::fs::write(&path, content).map_err(|e| format!("写入索引失败: {}", e))
}

fn normalize_index_term(term: &str) -> Option<String> {
    let normalized = term.trim().to_lowercase();
    if normalized.chars().count() >= 2 {
        Some(normalized)
    } else {
        None
    }
}

fn merge_index_terms(terms: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for term in terms {
        if let Some(normalized) = normalize_index_term(&term) {
            if seen.insert(normalized.clone()) {
                merged.push(normalized);
            }
        }
    }
    merged
}

fn stable_generated_index_id(index_type: &str, term: &str) -> String {
    let hash = stable_content_hash(term);
    format!("auto_{}_{}", index_type, &hash[..10])
}

fn skill_entry_search_text(entry: &SkillKBEntry) -> String {
    let passages_text = entry
        .exemplary_passages
        .iter()
        .map(|p| format!("{} {} {}", p.context, p.technique_notes, p.text))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "{} {} {} {} {} {} {}",
        entry.name,
        entry.description,
        entry.dimension,
        entry.tags.join(" "),
        entry.applicable_scenes.join(" "),
        entry.execution_instruction_template,
        passages_text
    )
    .to_lowercase()
}

fn dimension_terms(entry: &SkillKBEntry) -> Vec<String> {
    let mut terms = vec![entry.category.clone(), entry.dimension.clone()];
    terms.extend(entry.tags.clone());
    terms.extend(entry.applicable_scenes.clone());
    terms
}

fn emotion_terms(entry: &SkillKBEntry) -> Vec<String> {
    let text = skill_entry_search_text(entry);
    let candidates = [
        "情绪", "情感", "压迫", "紧张", "恐惧", "愤怒", "悲伤", "克制", "温柔", "暧昧", "孤独",
        "热血", "爽感", "治愈", "悬疑", "期待", "绝望", "希望", "冷静", "焦灼",
    ];
    candidates
        .iter()
        .filter(|term| text.contains(**term))
        .map(|term| term.to_string())
        .collect()
}

fn narrative_function_terms(entry: &SkillKBEntry) -> Vec<String> {
    let text = skill_entry_search_text(entry);
    let candidates = [
        "开篇",
        "承接",
        "铺垫",
        "伏笔",
        "转场",
        "反转",
        "高潮",
        "冲突",
        "推进",
        "揭示",
        "收束",
        "章尾",
        "钩子",
        "对话",
        "战斗",
        "动作",
        "场景",
        "设定",
        "主题",
        "人物塑造",
    ];
    candidates
        .iter()
        .filter(|term| text.contains(**term))
        .map(|term| term.to_string())
        .collect()
}

fn relationship_terms(entry: &SkillKBEntry) -> Vec<String> {
    let text = skill_entry_search_text(entry);
    let candidates = [
        "关系",
        "对峙",
        "师徒",
        "亲情",
        "友情",
        "爱情",
        "同伴",
        "敌人",
        "宿敌",
        "盟友",
        "上下级",
        "家族",
        "背叛",
        "信任",
        "试探",
        "误会",
        "和解",
        "牵制",
        "守护",
        "依赖",
    ];
    candidates
        .iter()
        .filter(|term| text.contains(**term))
        .map(|term| term.to_string())
        .collect()
}

fn terms_for_index_type(entry: &SkillKBEntry, index_type: &str) -> Vec<String> {
    match index_type {
        "scene" => dimension_terms(entry),
        "emotion" => emotion_terms(entry),
        "narrative_function" => narrative_function_terms(entry),
        "character_relationship" => relationship_terms(entry),
        _ => Vec::new(),
    }
}

fn build_generated_skill_indexes(entries: &[SkillKBEntry]) -> Vec<SkillIndex> {
    let specs = [
        (
            "scene",
            "场景类型",
            "按适用场景、维度和标签聚合的写作技能索引",
        ),
        ("emotion", "情绪目标", "按情绪渲染目标聚合的写作技能索引"),
        (
            "narrative_function",
            "叙事功能",
            "按章节功能和叙事用途聚合的写作技能索引",
        ),
        (
            "character_relationship",
            "角色关系",
            "按人物关系推进方式聚合的写作技能索引",
        ),
    ];

    let mut indexes = Vec::new();
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    for (index_type, label, description) in specs {
        let mut groups: HashMap<String, Vec<String>> = HashMap::new();
        for entry in entries {
            for term in merge_index_terms(terms_for_index_type(entry, index_type)) {
                groups.entry(term).or_default().push(entry.id.clone());
            }
        }

        let mut terms = groups.into_iter().collect::<Vec<_>>();
        terms.sort_by(|a, b| a.0.cmp(&b.0));
        for (term, mut entry_ids) in terms {
            entry_ids.sort();
            entry_ids.dedup();
            if entry_ids.is_empty() {
                continue;
            }
            indexes.push(SkillIndex {
                id: stable_generated_index_id(index_type, &term),
                index_type: index_type.into(),
                name: format!("{}：{}", label, term),
                description: description.into(),
                entry_ids,
                auto_tags: vec![term.clone()],
                query_terms: vec![term],
                generated: true,
                updated_at: now.clone(),
            });
        }
    }
    indexes
}

fn refresh_generated_skill_indexes(skill_dir: &Path) -> Result<Vec<SkillIndex>, String> {
    let mut indexes: Vec<SkillIndex> = read_skill_indexes(skill_dir)
        .into_iter()
        .filter(|index| !index.generated)
        .collect();
    let entries = read_all_skill_kb_entries(skill_dir);
    indexes.extend(build_generated_skill_indexes(&entries));
    write_skill_indexes(skill_dir, &indexes)?;
    Ok(indexes)
}

fn entry_matches_index(entry: &SkillKBEntry, index: &SkillIndex) -> bool {
    if index.entry_ids.contains(&entry.id) {
        return true;
    }
    let entry_tags = merge_index_terms(
        entry
            .tags
            .iter()
            .chain(entry.applicable_scenes.iter())
            .cloned(),
    );
    let auto_tags = merge_index_terms(index.auto_tags.clone());
    if !auto_tags.is_empty() && entry_tags.iter().any(|tag| auto_tags.contains(tag)) {
        return true;
    }
    let search_text = skill_entry_search_text(entry);
    merge_index_terms(index.query_terms.clone())
        .iter()
        .any(|term| search_text.contains(term))
}

fn score_skill_entry(entry: &SkillKBEntry, query_lower: &str, keywords: &[&str]) -> Option<usize> {
    let name_lower = entry.name.to_lowercase();
    let desc_lower = entry.description.to_lowercase();
    let tags_str = merge_index_terms(
        entry
            .tags
            .iter()
            .chain(entry.applicable_scenes.iter())
            .cloned(),
    )
    .join(" ");
    let dim_name = entry.dimension.to_lowercase();
    let instruction_lower = entry.execution_instruction_template.to_lowercase();
    let passages_text = entry
        .exemplary_passages
        .iter()
        .map(|p| format!("{} {} {}", p.context, p.technique_notes, p.text))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();

    if name_lower == query_lower {
        return Some(0);
    }
    if instruction_lower.contains(query_lower) {
        return Some(1);
    }
    if name_lower.contains(query_lower) {
        return Some(2);
    }
    if tags_str.contains(query_lower) {
        return Some(3);
    }
    if desc_lower.contains(query_lower) {
        return Some(4);
    }
    if passages_text.contains(query_lower) {
        return Some(5);
    }

    if !keywords.is_empty() {
        let searchable = format!(
            "{} {} {} {} {} {}",
            name_lower, desc_lower, tags_str, dim_name, instruction_lower, passages_text
        );
        let hit_count = keywords
            .iter()
            .filter(|kw| searchable.contains(**kw))
            .count();
        if hit_count > 0 {
            return Some(6 + keywords.len() - hit_count);
        }
    }
    None
}

fn read_skill_summary(skill_dir: &Path) -> SkillSummary {
    let path = skill_dir.join("summary.yaml");
    if !path.exists() {
        return SkillSummary::default();
    }
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(_) => return SkillSummary::default(),
    };
    serde_yaml::from_str(&content).unwrap_or_default()
}

fn write_skill_summary(skill_dir: &Path, summary: &SkillSummary) -> Result<(), String> {
    let path = skill_dir.join("summary.yaml");
    let content = serde_yaml::to_string(summary).map_err(|e| format!("序列化总结失败: {}", e))?;
    std::fs::write(&path, content).map_err(|e| format!("写入总结失败: {}", e))
}

fn read_yaml_or_default<T>(path: &Path) -> T
where
    T: DeserializeOwned + Default,
{
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_yaml::from_str(&content).ok())
        .unwrap_or_default()
}

fn write_yaml_file<T: Serialize>(path: &Path, value: &T, label: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建{}目录失败: {}", label, e))?;
    }
    let content =
        serde_yaml::to_string(value).map_err(|e| format!("序列化{}失败: {}", label, e))?;
    std::fs::write(path, content).map_err(|e| format!("写入{}失败: {}", label, e))
}

fn boundary_table_path(skill_dir: &Path, novel_id: &str) -> PathBuf {
    skill_dir
        .join("novels")
        .join(novel_id)
        .join("chapter_boundaries.yaml")
}

fn analysis_stage_path(skill_dir: &Path, novel_id: &str, filename: &str) -> PathBuf {
    skill_dir
        .join("novels")
        .join(novel_id)
        .join("analysis")
        .join("stages")
        .join(filename)
}

fn thin_read_path(skill_dir: &Path, novel_id: &str) -> PathBuf {
    analysis_stage_path(skill_dir, novel_id, "stage_1_thin_read.yaml")
}

fn budget_plan_path(skill_dir: &Path, novel_id: &str) -> PathBuf {
    analysis_stage_path(skill_dir, novel_id, "stage_0_budget_plan.yaml")
}

fn rolling_memory_path(skill_dir: &Path, novel_id: &str) -> PathBuf {
    analysis_stage_path(skill_dir, novel_id, "stage_2_rolling_memory.yaml")
}

fn build_stage_statuses(mode: &str, skill_dir: &Path, novel_id: &str) -> Vec<AnalysisStageStatus> {
    let stage_path = |filename: &str| {
        analysis_stage_path(skill_dir, novel_id, filename)
            .to_string_lossy()
            .to_string()
    };
    let coherent = mode == ANALYSIS_MODE_COHERENT_SERIAL;
    vec![
        AnalysisStageStatus {
            id: "stage_0_boundaries".into(),
            name: "Stage 0 章节边界".into(),
            status: "done".into(),
            detail: "已生成章节边界与安全预算计划".into(),
            artifact_path: budget_plan_path(skill_dir, novel_id)
                .to_string_lossy()
                .to_string(),
        },
        AnalysisStageStatus {
            id: "stage_1_thin_read".into(),
            name: "Stage 1 全书薄读".into(),
            status: if coherent { "pending" } else { "skipped" }.into(),
            detail: if coherent {
                "等待基于章节边界表生成全书薄读".into()
            } else {
                "快速并行模式跳过连贯薄读".into()
            },
            artifact_path: stage_path("stage_1_thin_read.yaml"),
        },
        AnalysisStageStatus {
            id: "stage_2_rolling".into(),
            name: "Stage 2 顺序滚动读章".into(),
            status: if coherent { "pending" } else { "skipped" }.into(),
            detail: if coherent {
                "等待逐章更新 rolling memory".into()
            } else {
                "快速并行模式保留旧批处理流程".into()
            },
            artifact_path: stage_path("stage_2_rolling_memory.yaml"),
        },
        AnalysisStageStatus {
            id: "stage_3_global".into(),
            name: "Stage 3 全局综合".into(),
            status: "pending".into(),
            detail: "等待合并维度、薄读和滚动记忆".into(),
            artifact_path: stage_path("stage_3_style_source.yaml"),
        },
        AnalysisStageStatus {
            id: "stage_4_kb".into(),
            name: "Stage 4 Skill KB".into(),
            status: "pending".into(),
            detail: "等待写入技能知识库".into(),
            artifact_path: skill_dir.join("knowledge").to_string_lossy().to_string(),
        },
        AnalysisStageStatus {
            id: "stage_5_indexes".into(),
            name: "Stage 5 索引与检索".into(),
            status: "pending".into(),
            detail: "等待生成场景、情绪、叙事功能和角色关系索引".into(),
            artifact_path: skill_dir.join("indexes.yaml").to_string_lossy().to_string(),
        },
    ]
}

fn set_stage_status(
    progress: &mut AnalysisProgress,
    stage_id: &str,
    status: &str,
    detail: impl Into<String>,
) {
    if let Some(stage) = progress
        .stage_statuses
        .iter_mut()
        .find(|s| s.id == stage_id)
    {
        stage.status = status.into();
        stage.detail = detail.into();
    }
}

fn read_chapter_boundaries(skill_dir: &Path, novel_id: &str) -> Option<ChapterBoundaryTable> {
    let content = std::fs::read_to_string(boundary_table_path(skill_dir, novel_id)).ok()?;
    serde_yaml::from_str(&content).ok()
}

fn write_chapter_boundaries(
    skill_dir: &Path,
    novel_id: &str,
    table: &ChapterBoundaryTable,
) -> Result<(), String> {
    let path = boundary_table_path(skill_dir, novel_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建章节边界目录失败: {}", e))?;
    }
    let content =
        serde_yaml::to_string(table).map_err(|e| format!("序列化章节边界表失败: {}", e))?;
    std::fs::write(path, content).map_err(|e| format!("写入章节边界表失败: {}", e))
}

fn stable_content_hash(text: &str) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn project_style_skill_id(project_path: &str) -> String {
    format!("project_style_{}", stable_content_hash(project_path))
}

fn project_sample_id(project_path: &str, title: &str, chapter: usize, content: &str) -> String {
    let hash = stable_content_hash(&format!("{}:{}:{}", project_path, title, content.trim()));
    format!("project_style_{}_{}", chapter, &hash[..10])
}

fn read_project_theme(project_path: &str) -> Option<serde_json::Value> {
    let path = Path::new(project_path).join("config").join("theme.yaml");
    let content = std::fs::read_to_string(path).ok()?;
    serde_yaml::from_str::<serde_json::Value>(&content).ok()
}

fn json_theme_string(theme: Option<&serde_json::Value>, key: &str) -> String {
    theme
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string()
}

fn json_theme_string_vec(theme: Option<&serde_json::Value>, key: &str) -> Vec<String> {
    theme
        .and_then(|value| value.get(key))
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str())
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn push_unique_summary_line(lines: &mut Vec<String>, line: impl Into<String>) {
    let line = line.into();
    let trimmed = line.trim();
    if !trimmed.is_empty() && !lines.iter().any(|item| item == trimmed) {
        lines.push(trimmed.to_string());
    }
}

fn default_project_style_summary(
    project_title: &str,
    theme: Option<&serde_json::Value>,
) -> SkillSummary {
    let genre = json_theme_string(theme, "genre");
    let core_conflict = json_theme_string(theme, "core_conflict");
    let plot_outline = json_theme_string(theme, "plot_outline");
    let ending_direction = json_theme_string(theme, "ending_direction");
    let protagonist_arc = json_theme_string(theme, "protagonist_arc");
    let themes = json_theme_string_vec(theme, "themes");
    let forbidden_moves = json_theme_string_vec(theme, "forbidden_moves");

    let mut core_characteristics = vec![
        "优先保持本书已有章节形成的表达习惯，不生硬模仿外部作品。".into(),
        "正文风格必须服务当前章节契约、人物状态和长篇连续性。".into(),
    ];
    if !genre.is_empty() {
        push_unique_summary_line(&mut core_characteristics, format!("题材基调：{}。", genre));
    }
    if !core_conflict.is_empty() {
        push_unique_summary_line(
            &mut core_characteristics,
            format!(
                "核心冲突必须长期贯穿：{}。",
                compact_text_sample(&core_conflict, 140)
            ),
        );
    }
    if !themes.is_empty() {
        push_unique_summary_line(
            &mut core_characteristics,
            format!("主题表达要稳定围绕：{}。", themes.join("、")),
        );
    }
    if !protagonist_arc.is_empty() {
        push_unique_summary_line(
            &mut core_characteristics,
            format!(
                "主角弧线不得漂移：{}。",
                compact_text_sample(&protagonist_arc, 140)
            ),
        );
    }

    let mut style_portrait = vec![
        "沿用本书已确认章节的句长、镜头密度、对白节奏和叙事颗粒度。".into(),
        "优先复现本书核心人物的口吻差异和情绪表达方式。".into(),
    ];
    if !plot_outline.is_empty() {
        push_unique_summary_line(
            &mut style_portrait,
            format!(
                "所有局部场景都要贴合全书走向：{}。",
                compact_text_sample(&plot_outline, 180)
            ),
        );
    }

    let mut ending_hook_model = vec!["章尾用新信息、新风险或关系变化收束，避免机械悬念。".into()];
    if !ending_direction.is_empty() {
        push_unique_summary_line(
            &mut ending_hook_model,
            format!(
                "中后期推进要服务结局方向：{}。",
                compact_text_sample(&ending_direction, 140)
            ),
        );
    }

    let mut banned_writing_patterns = vec![
        "不要用提纲式句子代替正文场景。".into(),
        "不要输出作者说明、分析报告或写作计划。".into(),
    ];
    for item in forbidden_moves {
        push_unique_summary_line(
            &mut banned_writing_patterns,
            format!("不得违背初始化禁写方向：{}。", item),
        );
    }

    let mut suitable_genres = vec!["当前项目".into()];
    if !genre.is_empty() {
        push_unique_summary_line(&mut suitable_genres, genre.clone());
    }

    SkillSummary {
        schema_version: 3,
        overall_style: if !core_conflict.is_empty() || !genre.is_empty() {
            let genre_label = if genre.is_empty() {
                String::new()
            } else {
                format!("「{}」", genre)
            };
            format!(
                "《{}》项目内生风格 skill：以初始化确认的{}全书方向与本书已确认章节为准，统一叙事视角、节奏、对白习惯、情绪推进和章尾收束；核心冲突、主题、主角弧线与结局方向不得漂移。",
                project_title, genre_label
            )
        } else {
            format!(
                "《{}》项目内生风格 skill：以本书已确认章节为准，统一叙事视角、节奏、对白习惯、情绪推进和章尾收束。",
                project_title
            )
        },
        core_characteristics,
        strengths: vec!["可随章节保存不断沉淀本书自己的风格约束。".into()],
        suitable_genres,
        style_portrait,
        pacing_model: vec![
            "开篇承接上一章有效动作或情绪余波，中段推进本章必写点，结尾留下自然变化或钩子。".into(),
        ],
        emotion_modules: vec![SkillSummaryModule {
            title: "本书情绪连续性".into(),
            principles: vec!["情绪变化来自事件、选择和关系变化，不用总结腔替代体验。".into()],
            execution_rules: vec!["每章至少让一个角色的态度、判断或关系状态发生可感知变化。".into()],
            source_chapters: Vec::new(),
        }],
        character_methods: vec![SkillSummaryModule {
            title: "角色一致性".into(),
            principles: vec!["角色行为必须继承知识库与上一章状态。".into()],
            execution_rules: vec!["写动作和对白前先确认当前身份、目标、关系和场景位置。".into()],
            source_chapters: Vec::new(),
        }],
        dialogue_methods: Vec::new(),
        ending_hook_model,
        banned_writing_patterns,
        sentence_rhythm: vec![
            "优先继承本书已保存章节的平均句长、长短句比例和停顿习惯；没有足够样本前保持自然中等句长。".into(),
        ],
        paragraph_texture: vec![
            "段落以场景动作、对白回合和情绪转折自然分段；避免把提纲压成一个长段。".into(),
        ],
        punctuation_habits: vec![
            "标点服务情绪强度：逗号承接动作，句号落定判断，问号/叹号只在角色情绪确有变化时使用。".into(),
        ],
        diction_lexicon: vec![
            "词汇优先使用本书题材、人物身份和初始化世界观已经确认的表达，不临时换成外部作品口吻。".into(),
        ],
        imagery_motifs: vec![
            "反复意象必须来自本书已经出现或初始化确认的物件、地点、情绪线索，不能凭空添加象征系统。".into(),
        ],
        narrative_distance: vec![
            "叙述距离跟随当前章节视角：贴近角色判断和感官，不跳出正文解释作者意图。".into(),
        ],
        dialogue_fingerprint: vec![
            "对白要继承人物关系和上一章状态；每轮对白至少承担试探、遮掩、推进或情绪变化之一。".into(),
        ],
        scene_entry_exit: vec![
            "入场先承接上一章有效动作/情绪余波，退场用新信息、关系变化或风险钩子收束。".into(),
        ],
        transition_formulas: vec![
            "转场优先使用动作后果、时间压力、物件状态或人物目光变化，不用作者总结硬切。".into(),
        ],
        prose_do_rules: vec![
            "先确认本章契约和全书方向，再按本书样本的句法、段落、对白密度落笔。".into(),
            "若外部 Skill 与本书已保存风格冲突，以本书内生风格和章节连续性为准。".into(),
        ],
        prose_avoid_rules: vec![
            "不要把初始化设定改写成新设定，不要为了爽点牺牲角色状态连续性。".into(),
            "不要输出写作说明、风格分析、提纲句或 AI 工程痕迹。".into(),
        ],
        micro_examples: Vec::new(),
    }
}

fn is_generic_project_style_summary(summary: &SkillSummary, project_title: &str) -> bool {
    summary.overall_style.trim().is_empty()
        || (summary
            .overall_style
            .contains(&format!("《{}》项目内生风格 skill", project_title))
            && !summary.overall_style.contains("初始化确认")
            && summary
                .core_characteristics
                .iter()
                .all(|item| !item.contains("核心冲突") && !item.contains("题材基调")))
}

fn enrich_project_style_summary_from_theme(
    skill_dir: &Path,
    project_title: &str,
    theme: Option<&serde_json::Value>,
) -> Result<bool, String> {
    if theme.is_none() {
        return Ok(false);
    }
    let existing = read_skill_summary(skill_dir);
    if !is_generic_project_style_summary(&existing, project_title) {
        return Ok(false);
    }
    let enriched = default_project_style_summary(project_title, theme);
    write_skill_summary(skill_dir, &enriched)?;
    Ok(true)
}

fn make_chapter_id(index: usize, title: &str, content: &str) -> String {
    let normalized_title = title
        .chars()
        .filter(|c| {
            c.is_ascii_alphanumeric()
                || *c == '_'
                || *c == '-'
                || ('\u{4e00}'..='\u{9fff}').contains(c)
        })
        .take(24)
        .collect::<String>();
    let title_part = if normalized_title.is_empty() {
        "chapter".to_string()
    } else {
        normalized_title
    };
    format!(
        "ch_{:04}_{}_{}",
        index,
        title_part,
        &stable_content_hash(content)[..8]
    )
}

fn chapter_boundary_confidence(
    title: &str,
    content: &str,
    detection_method: &str,
    total_chapters: usize,
) -> f64 {
    let mut score: f64 = if detection_method == "custom_regex" {
        0.86
    } else {
        0.78
    };
    if title != "全文" && !title.trim().is_empty() {
        score += 0.06;
    }
    if content.chars().count() >= 500 {
        score += 0.04;
    }
    if total_chapters >= 5 {
        score += 0.04;
    }
    score.clamp(0.35, 0.98)
}

fn build_chapter_boundary_table(
    novel_id: &str,
    source_file: &str,
    chapters: &[(String, String)],
    detection_method: &str,
    status: &str,
) -> ChapterBoundaryTable {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let mut cursor = 0usize;
    let total_chapters = chapters.len();
    let boundaries: Vec<ChapterBoundary> = chapters
        .iter()
        .enumerate()
        .map(|(i, (title, content))| {
            let chapter_index = i + 1;
            let char_count = content.chars().count();
            let start_offset = cursor;
            cursor += char_count;
            let end_offset = cursor;
            ChapterBoundary {
                chapter_id: make_chapter_id(chapter_index, title, content),
                filename: format!("{:03}.txt", chapter_index),
                chapter_index,
                title: title.clone(),
                char_count,
                start_offset,
                end_offset,
                confidence: chapter_boundary_confidence(
                    title,
                    content,
                    detection_method,
                    total_chapters,
                ),
                content_hash: stable_content_hash(content),
            }
        })
        .collect();
    let confidence = if boundaries.is_empty() {
        0.0
    } else {
        boundaries.iter().map(|b| b.confidence).sum::<f64>() / boundaries.len() as f64
    };

    ChapterBoundaryTable {
        schema_version: 1,
        novel_id: novel_id.to_string(),
        source_file: source_file.to_string(),
        status: status.to_string(),
        detection_method: detection_method.to_string(),
        confidence,
        total_chapters,
        total_chars: boundaries.iter().map(|b| b.char_count).sum(),
        chapters: boundaries,
        created_at: now.clone(),
        updated_at: now,
    }
}

fn json_string_array(value: Option<&serde_json::Value>) -> Vec<String> {
    value
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn extract_json_value(text: &str) -> Option<serde_json::Value> {
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        return Some(value);
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&text[start..=end]).ok()
}

fn compact_text_sample(text: &str, sample_chars: usize) -> String {
    if sample_chars == 0 {
        return String::new();
    }
    let total = text.chars().count();
    if total <= sample_chars * 2 {
        return text.chars().take(sample_chars * 2).collect::<String>();
    }
    let head = text.chars().take(sample_chars).collect::<String>();
    let tail = text
        .chars()
        .rev()
        .take(sample_chars)
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    format!("{}……{}", head, tail)
}

#[derive(Debug, Clone, Default)]
struct StyleFingerprint {
    avg_sentence_len: f64,
    avg_paragraph_len: f64,
    dialogue_ratio: f64,
    short_sentence_ratio: f64,
    long_sentence_ratio: f64,
    comma_density: f64,
    exclamation_density: f64,
    question_density: f64,
    semicolon_density: f64,
    paragraph_count: f64,
}

impl StyleFingerprint {
    fn to_vec(&self) -> [f64; 10] {
        [
            self.avg_sentence_len / 60.0,
            self.avg_paragraph_len / 260.0,
            self.dialogue_ratio,
            self.short_sentence_ratio,
            self.long_sentence_ratio,
            self.comma_density * 20.0,
            self.exclamation_density * 60.0,
            self.question_density * 60.0,
            self.semicolon_density * 80.0,
            self.paragraph_count / 80.0,
        ]
    }
}

fn sentence_delimiter(ch: char) -> bool {
    matches!(ch, '。' | '！' | '？' | '!' | '?' | '…')
}

fn build_style_fingerprint(text: &str) -> StyleFingerprint {
    let paragraphs = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    let paragraph_count = paragraphs.len().max(1) as f64;
    let char_count = text.chars().filter(|ch| !ch.is_whitespace()).count().max(1) as f64;
    let paragraph_chars = paragraphs
        .iter()
        .map(|line| line.chars().filter(|ch| !ch.is_whitespace()).count())
        .sum::<usize>() as f64;

    let mut sentence_lens = Vec::new();
    let mut current_len = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        current_len += 1;
        if sentence_delimiter(ch) {
            sentence_lens.push(current_len);
            current_len = 0;
        }
    }
    if current_len > 0 {
        sentence_lens.push(current_len);
    }
    let sentence_count = sentence_lens.len().max(1) as f64;
    let avg_sentence_len = sentence_lens.iter().sum::<usize>() as f64 / sentence_count;
    let short_sentence_ratio =
        sentence_lens.iter().filter(|len| **len <= 18).count() as f64 / sentence_count;
    let long_sentence_ratio =
        sentence_lens.iter().filter(|len| **len >= 55).count() as f64 / sentence_count;
    let dialogue_lines = paragraphs
        .iter()
        .filter(|line| {
            line.starts_with('“')
                || line.starts_with('"')
                || line.contains('”')
                || line.contains("道：")
                || line.contains("说：")
        })
        .count() as f64;

    let count_marks = |marks: &[char]| -> f64 {
        text.chars()
            .filter(|ch| marks.iter().any(|mark| mark == ch))
            .count() as f64
            / char_count
    };

    StyleFingerprint {
        avg_sentence_len,
        avg_paragraph_len: paragraph_chars / paragraph_count,
        dialogue_ratio: dialogue_lines / paragraph_count,
        short_sentence_ratio,
        long_sentence_ratio,
        comma_density: count_marks(&['，', ',']),
        exclamation_density: count_marks(&['！', '!']),
        question_density: count_marks(&['？', '?']),
        semicolon_density: count_marks(&['；', ';']),
        paragraph_count,
    }
}

fn concise_fingerprint_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    format!("{:.1}", value)
}

fn summarize_style_fingerprint(fingerprint: &StyleFingerprint) -> Vec<String> {
    vec![
        format!(
            "句式节奏：平均句长约{}字，短句占比{}%，长句占比{}%；写作时按相近长短句比例组织，不要突然全章变成口号式短句或说明式长句。",
            concise_fingerprint_number(fingerprint.avg_sentence_len),
            concise_fingerprint_number(fingerprint.short_sentence_ratio * 100.0),
            concise_fingerprint_number(fingerprint.long_sentence_ratio * 100.0)
        ),
        format!(
            "段落纹理：平均段落约{}字，正文段落数参考{}段；写作时保持段落颗粒度，避免大段讲解挤压场景。",
            concise_fingerprint_number(fingerprint.avg_paragraph_len),
            concise_fingerprint_number(fingerprint.paragraph_count)
        ),
        format!(
            "对白密度：对白/引语段落约占{}%；写作时让对白密度接近样本，并让对白承担动作、试探或关系变化。",
            concise_fingerprint_number(fingerprint.dialogue_ratio * 100.0)
        ),
        format!(
            "标点习惯：逗号密度{}%，问号{}%，叹号{}%，分号{}%；写作时按该密度控制停顿和情绪强度。",
            concise_fingerprint_number(fingerprint.comma_density * 100.0),
            concise_fingerprint_number(fingerprint.question_density * 100.0),
            concise_fingerprint_number(fingerprint.exclamation_density * 100.0),
            concise_fingerprint_number(fingerprint.semicolon_density * 100.0)
        ),
    ]
}

fn source_text_from_entries<'a>(entries: impl Iterator<Item = &'a SkillKBEntry>) -> String {
    entries
        .flat_map(|entry| {
            std::iter::once(entry.description.as_str())
                .chain(std::iter::once(
                    entry.execution_instruction_template.as_str(),
                ))
                .chain(
                    entry
                        .exemplary_passages
                        .iter()
                        .map(|passage| passage.text.as_str()),
                )
        })
        .filter(|text| !text.trim().is_empty())
        .take(80)
        .collect::<Vec<_>>()
        .join("\n")
}

fn collect_top_terms(text: &str, limit: usize) -> Vec<String> {
    let stop_terms: HashSet<&'static str> = [
        "一个", "一种", "一声", "一下", "自己", "没有", "已经", "只是", "不是", "然后", "这里",
        "那里", "这个", "那个", "他们", "她们", "我们", "你们", "什么", "时候", "章节", "本章",
        "写作", "技巧", "风格", "描写", "人物", "场景", "后续", "应该",
    ]
    .into_iter()
    .collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let chars = text.chars().collect::<Vec<_>>();
    for window in 2..=4 {
        if chars.len() < window {
            continue;
        }
        for i in 0..=chars.len() - window {
            let token = chars[i..i + window].iter().collect::<String>();
            if !token
                .chars()
                .all(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch))
            {
                continue;
            }
            if stop_terms.contains(token.as_str()) {
                continue;
            }
            *counts.entry(token).or_insert(0) += 1;
        }
    }
    let mut ranked = counts.into_iter().collect::<Vec<_>>();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .take(limit)
        .map(|(term, _)| term)
        .collect()
}

fn micro_examples_from_entries<'a>(
    entries: impl Iterator<Item = &'a SkillKBEntry>,
    limit: usize,
) -> Vec<SkillMicroExample> {
    let mut examples = Vec::new();
    for entry in entries {
        for passage in &entry.exemplary_passages {
            let text = passage.text.trim();
            if text.is_empty() {
                continue;
            }
            examples.push(SkillMicroExample {
                text: truncate_chars(text, 120),
                technique: truncate_chars(
                    if passage.technique_notes.trim().is_empty() {
                        &entry.description
                    } else {
                        &passage.technique_notes
                    },
                    120,
                ),
                transfer_rule: truncate_chars(
                    if entry.execution_instruction_template.trim().is_empty() {
                        "写作时迁移这段的句式节奏、段落颗粒度和情绪落点，不复制剧情事实。"
                    } else {
                        &entry.execution_instruction_template
                    },
                    160,
                ),
                source_chapter: passage.chapter,
            });
            if examples.len() >= limit {
                return examples;
            }
        }
    }
    examples
}

fn fill_summary_micro_style_from_entries(
    summary: &mut SkillSummary,
    all_entries: &[&SkillKBEntry],
) {
    let source_text = source_text_from_entries(all_entries.iter().copied());
    if source_text.trim().is_empty() {
        return;
    }
    let fingerprint = build_style_fingerprint(&source_text);
    let fingerprint_lines = summarize_style_fingerprint(&fingerprint);
    if summary.sentence_rhythm.is_empty() {
        summary.sentence_rhythm = fingerprint_lines.iter().take(1).cloned().collect();
    }
    if summary.paragraph_texture.is_empty() {
        summary.paragraph_texture = fingerprint_lines.iter().skip(1).take(1).cloned().collect();
    }
    if summary.dialogue_fingerprint.is_empty() {
        summary.dialogue_fingerprint = fingerprint_lines.iter().skip(2).take(1).cloned().collect();
    }
    if summary.punctuation_habits.is_empty() {
        summary.punctuation_habits = fingerprint_lines.iter().skip(3).take(1).cloned().collect();
    }
    if summary.diction_lexicon.is_empty() {
        let terms = collect_top_terms(&source_text, 12);
        if !terms.is_empty() {
            summary.diction_lexicon = vec![format!(
                "高频词感/语料纹理：{}。写作时可借鉴词感密度，但不得强行塞词。",
                terms.join("、")
            )];
        }
    }
    if summary.prose_do_rules.is_empty() {
        summary.prose_do_rules = vec![
            "先模仿句法、段落、停顿和对白功能，再承载当前章节契约；风格只能服务剧情连续性。".into(),
            "短范例只作为文笔纹理锚点，迁移写法，不迁移原书人物、设定或剧情事实。".into(),
        ];
    }
    if summary.prose_avoid_rules.is_empty() {
        summary.prose_avoid_rules = vec![
            "不要把 Skill 写成评论腔、教学腔或模板清单，正文必须是沉浸式小说段落。".into(),
            "不要为了模仿而复制范文情节、专名、设定或长句结构。".into(),
        ];
    }
    if summary.micro_examples.is_empty() {
        summary.micro_examples = micro_examples_from_entries(all_entries.iter().copied(), 6);
    }
}

fn style_similarity(a: &StyleFingerprint, b: &StyleFingerprint) -> f64 {
    let av = a.to_vec();
    let bv = b.to_vec();
    let distance = av
        .iter()
        .zip(bv.iter())
        .map(|(left, right)| {
            let diff = left - right;
            diff * diff
        })
        .sum::<f64>()
        .sqrt();
    (1.0 / (1.0 + distance)).clamp(0.0, 1.0)
}

fn best_project_style_similarity(content: &str, entries: &[SkillKBEntry]) -> Option<f64> {
    let current = build_style_fingerprint(content);
    entries
        .iter()
        .flat_map(|entry| entry.exemplary_passages.iter())
        .map(|passage| style_similarity(&current, &build_style_fingerprint(&passage.text)))
        .filter(|score| score.is_finite())
        .max_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
}

fn deterministic_thin_read_summary(
    novel_id: &str,
    boundary_table: &ChapterBoundaryTable,
) -> ThinReadSummary {
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let first = boundary_table
        .chapters
        .first()
        .map(|c| c.title.clone())
        .unwrap_or_default();
    let last = boundary_table
        .chapters
        .last()
        .map(|c| c.title.clone())
        .unwrap_or_default();
    let mid = boundary_table
        .chapters
        .get(boundary_table.chapters.len().saturating_div(2))
        .map(|c| c.title.clone())
        .unwrap_or_default();
    ThinReadSummary {
        schema_version: 1,
        novel_id: novel_id.to_string(),
        mainline_overview: format!(
            "基于章节边界表完成全书薄读索引：共{}章、约{}字。起点「{}」，中段「{}」，收束「{}」。具体人物与因果需以后续顺序滚动读章为准。",
            boundary_table.total_chapters, boundary_table.total_chars, first, mid, last
        ),
        initial_characters: Vec::new(),
        genre_selling_points: Vec::new(),
        emotion_curve_draft: vec![
            format!("开篇: {}", first),
            format!("中段: {}", mid),
            format!("末段: {}", last),
        ],
        style_draft: vec!["待 Stage 2 顺序滚动读章确认，不从标题补设定。".into()],
        chapter_index: boundary_table
            .chapters
            .iter()
            .map(|c| ThinReadChapterMarker {
                chapter_index: c.chapter_index,
                title: c.title.clone(),
                char_count: c.char_count,
                role_hint: "待滚动读章确认".into(),
            })
            .collect(),
        source_chapters: boundary_table
            .chapters
            .iter()
            .map(|c| c.chapter_index)
            .collect(),
        created_at: now.clone(),
        updated_at: now,
    }
}

fn build_thin_read_prompt(
    boundary_table: &ChapterBoundaryTable,
    chapters: &[(ChapterBoundary, String)],
) -> String {
    let sample_chars = if chapters.len() > 240 {
        0
    } else if chapters.len() > 120 {
        60
    } else {
        120
    };
    let mut chapter_lines = String::new();
    for (boundary, text) in chapters {
        let sample = compact_text_sample(text, sample_chars);
        chapter_lines.push_str(&format!(
            "\n- 第{}章 | {} | {}字 | file={} | id={}{}",
            boundary.chapter_index,
            boundary.title,
            boundary.char_count,
            boundary.filename,
            boundary.chapter_id,
            if sample.is_empty() {
                String::new()
            } else {
                format!("\n  样本: {}", sample)
            }
        ));
    }

    format!(
        r#"请基于章节边界表做“全书薄读”，不要一次性复述全文，不要补设定；无法确认的内容写成待确认缺口。

请只输出 JSON：
{{
  "mainline_overview": "全书主线概览，基于可见标题和样本，不能编造",
  "initial_characters": ["能从薄读确认的人物/势力；不确定则留空"],
  "genre_selling_points": ["题材/卖点"],
  "emotion_curve_draft": ["开端/推进/转折/收束的情绪曲线初稿"],
  "style_draft": ["全书风格初稿，必须是可执行写作观察"]
}}

章节总数: {}
总字数: {}
边界置信度: {:.2}
章节边界与样本：
{}"#,
        boundary_table.total_chapters,
        boundary_table.total_chars,
        boundary_table.confidence,
        chapter_lines
    )
}

fn parse_thin_read_summary(
    novel_id: &str,
    content: &str,
    boundary_table: &ChapterBoundaryTable,
) -> Option<ThinReadSummary> {
    let value = extract_json_value(content)?;
    let mut summary = deterministic_thin_read_summary(novel_id, boundary_table);
    summary.mainline_overview = value
        .get("mainline_overview")
        .and_then(|v| v.as_str())
        .unwrap_or(&summary.mainline_overview)
        .trim()
        .to_string();
    summary.initial_characters = json_string_array(value.get("initial_characters"));
    summary.genre_selling_points = json_string_array(value.get("genre_selling_points"));
    summary.emotion_curve_draft = json_string_array(value.get("emotion_curve_draft"));
    summary.style_draft = json_string_array(value.get("style_draft"));
    Some(summary)
}

async fn load_or_generate_thin_read(
    client: &reqwest::Client,
    api_url: &str,
    api_key: &str,
    model: &str,
    output_max_tokens: u32,
    skill_dir: &Path,
    novel_id: &str,
    boundary_table: &ChapterBoundaryTable,
    chapters: &[(ChapterBoundary, String)],
) -> ThinReadSummary {
    let path = thin_read_path(skill_dir, novel_id);
    if path.exists() {
        let cached: ThinReadSummary = read_yaml_or_default(&path);
        if cached.schema_version == 1 && !cached.mainline_overview.trim().is_empty() {
            return cached;
        }
    }

    let fallback = deterministic_thin_read_summary(novel_id, boundary_table);
    let prompt = build_thin_read_prompt(boundary_table, chapters);
    let body = build_chat_completion_body(
        model.to_string(),
        serde_json::json!([
            {"role": "system", "content": "你是长篇小说结构分析师。你只做可溯源薄读，不编造未在材料中出现的设定。"},
            {"role": "user", "content": prompt}
        ]),
        0.2,
        output_max_tokens,
        false,
        Some(serde_json::json!({"type": "json_object"})),
    );

    let generated = match tokio::time::timeout(
        std::time::Duration::from_secs(180),
        client
            .post(api_url)
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send(),
    )
    .await
    {
        Ok(Ok(r)) if r.status().is_success() => match r.json::<serde_json::Value>().await {
            Ok(json) => json["choices"][0]["message"]["content"]
                .as_str()
                .and_then(|content| parse_thin_read_summary(novel_id, content, boundary_table))
                .unwrap_or_else(|| fallback.clone()),
            Err(_) => fallback.clone(),
        },
        _ => fallback.clone(),
    };

    let _ = write_yaml_file(&path, &generated, "全书薄读");
    generated
}

fn thin_read_to_prompt(summary: &ThinReadSummary) -> String {
    format!(
        "主线概览: {}\n角色初表: {}\n题材/卖点: {}\n情绪曲线: {}\n风格初稿: {}",
        summary.mainline_overview,
        summary.initial_characters.join("、"),
        summary.genre_selling_points.join("、"),
        summary.emotion_curve_draft.join(" / "),
        summary.style_draft.join(" / ")
    )
}

fn new_rolling_memory(novel_id: &str) -> RollingMemory {
    RollingMemory {
        schema_version: 1,
        novel_id: novel_id.to_string(),
        updated_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        ..Default::default()
    }
}

fn load_rolling_memory(skill_dir: &Path, novel_id: &str) -> RollingMemory {
    let path = rolling_memory_path(skill_dir, novel_id);
    let mut memory: RollingMemory = read_yaml_or_default(&path);
    if memory.schema_version != 1 || memory.novel_id.is_empty() {
        memory = new_rolling_memory(novel_id);
    }
    memory
}

fn rolling_memory_to_prompt(memory: &RollingMemory) -> String {
    let recent = memory
        .chapter_summaries
        .iter()
        .rev()
        .take(5)
        .map(|s| format!("第{}章 {}: {}", s.chapter_index, s.title, s.summary))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "已处理章节: {:?}\n近期摘要:\n{}\n风格观察: {}\n局部技巧: {}\n状态变化: {}\n缺口: {}",
        memory.processed_chapters,
        recent,
        memory.style_observations.join("；"),
        memory.local_techniques.join("；"),
        memory.state_changes.join("；"),
        memory.open_questions.join("；")
    )
}

fn normalize_whitespace_for_summary(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn compact_summary_segment(text: &str, start: usize, max_chars: usize) -> String {
    normalize_whitespace_for_summary(&text.chars().skip(start).take(max_chars).collect::<String>())
}

fn deterministic_chapter_summary(boundary: &ChapterBoundary, text: &str) -> String {
    let cleaned = normalize_whitespace_for_summary(text);
    if cleaned.is_empty() {
        return format!(
            "第{}章《{}》正文为空或无法读取，需回源章节复查。",
            boundary.chapter_index, boundary.title
        );
    }
    let char_count = cleaned.chars().count();
    let head = compact_summary_segment(&cleaned, 0, 90);
    let mid_start = char_count.saturating_sub(90) / 2;
    let mid = compact_summary_segment(&cleaned, mid_start, 90);
    let tail_start = char_count.saturating_sub(110);
    let tail = compact_summary_segment(&cleaned, tail_start, 110);
    let mut parts = Vec::new();
    if !head.is_empty() {
        parts.push(format!("开段锚点：{}", head));
    }
    if !mid.is_empty() && mid != head {
        parts.push(format!("中段推进：{}", mid));
    }
    if !tail.is_empty() && tail != head && tail != mid {
        parts.push(format!("章尾落点：{}", tail));
    }
    format!(
        "第{}章《{}》本地摘要：{}",
        boundary.chapter_index,
        boundary.title,
        parts.join("；")
    )
}

fn deterministic_chapter_mood(text: &str) -> String {
    let sample = text.chars().take(1200).collect::<String>();
    let action_hits = ["杀", "刀", "剑", "拳", "血", "冲", "战", "怒"]
        .iter()
        .filter(|term| sample.contains(**term))
        .count();
    let dialogue_hits = sample.matches('“').count() + sample.matches('"').count();
    let suspense_hits = ["忽然", "却", "竟", "只见", "谁知", "不料"]
        .iter()
        .filter(|term| sample.contains(**term))
        .count();
    if action_hits >= 3 {
        "动作冲突/高压推进".into()
    } else if dialogue_hits >= 4 {
        "对白驱动/关系试探".into()
    } else if suspense_hits >= 2 {
        "悬念转折/信息推进".into()
    } else {
        "叙事推进/风格观测".into()
    }
}

fn is_placeholder_rolling_summary(summary: &str) -> bool {
    let text = summary.trim();
    text.is_empty()
        || (text.starts_with("已读第") && text.contains("具体情节以源章节为准"))
        || text == "本章具体情节以源章节为准"
}

fn meaningful_rolling_summary(summary: &str) -> bool {
    let text = summary.trim();
    !is_placeholder_rolling_summary(text) && text.chars().count() >= 18
}

fn fallback_rolling_update(
    chapters: &[(ChapterBoundary, String)],
    batch_results: &[BatchAnalysisResult],
) -> RollingUpdate {
    let technique_names: Vec<String> = batch_results
        .iter()
        .flat_map(|r| r.patterns.iter().map(|p| p.name.clone()))
        .filter(|name| !name.trim().is_empty())
        .collect();
    RollingUpdate {
        chapter_summaries: chapters
            .iter()
            .map(|(boundary, text)| RollingChapterSummary {
                chapter_index: boundary.chapter_index,
                title: boundary.title.clone(),
                source_chapter_id: boundary.chapter_id.clone(),
                content_hash: boundary.content_hash.clone(),
                summary: deterministic_chapter_summary(boundary, text),
                mood: deterministic_chapter_mood(text),
            })
            .collect(),
        style_observations: Vec::new(),
        local_techniques: technique_names,
        state_changes: Vec::new(),
        open_questions: Vec::new(),
    }
}

fn parse_rolling_update(
    value: &serde_json::Value,
    chapters: &[(ChapterBoundary, String)],
    batch_results: &[BatchAnalysisResult],
) -> (RollingUpdate, RollingUpdateQuality) {
    let fallback = fallback_rolling_update(chapters, batch_results);
    let Some(obj) = value.get("rolling_update") else {
        return (fallback, RollingUpdateQuality::DeterministicFallback);
    };

    let mut update = RollingUpdate {
        style_observations: json_string_array(obj.get("style_observations")),
        local_techniques: json_string_array(obj.get("local_techniques")),
        state_changes: json_string_array(obj.get("state_changes")),
        open_questions: json_string_array(obj.get("open_questions")),
        ..Default::default()
    };
    let mut used_fallback = false;

    if let Some(items) = obj.get("chapter_summaries").and_then(|v| v.as_array()) {
        for (idx, item) in items.iter().enumerate() {
            let chapter_no = item
                .get("chapter")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let source = chapter_no
                .and_then(|target| {
                    chapters
                        .iter()
                        .find(|(boundary, _)| boundary.chapter_index == target)
                })
                .or_else(|| chapters.get(idx))
                .or_else(|| chapters.first());
            if let Some((boundary, text)) = source {
                let parsed_summary = item
                    .get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let parsed_mood = item
                    .get("mood")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let summary_from_model = meaningful_rolling_summary(&parsed_summary);
                let mood_from_model = !parsed_mood.trim().is_empty();
                if !summary_from_model || !mood_from_model {
                    used_fallback = true;
                }
                update.chapter_summaries.push(RollingChapterSummary {
                    chapter_index: boundary.chapter_index,
                    title: item
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&boundary.title)
                        .to_string(),
                    source_chapter_id: boundary.chapter_id.clone(),
                    content_hash: boundary.content_hash.clone(),
                    summary: if summary_from_model {
                        parsed_summary
                    } else {
                        deterministic_chapter_summary(boundary, text)
                    },
                    mood: if mood_from_model {
                        parsed_mood
                    } else {
                        deterministic_chapter_mood(text)
                    },
                });
            }
        }
    }

    if update.chapter_summaries.is_empty() {
        update.chapter_summaries = fallback.chapter_summaries.clone();
    } else {
        let mut by_chapter: HashMap<usize, RollingChapterSummary> = update
            .chapter_summaries
            .into_iter()
            .map(|summary| (summary.chapter_index, summary))
            .collect();
        for fallback_summary in fallback.chapter_summaries {
            match by_chapter.get(&fallback_summary.chapter_index) {
                Some(existing) if meaningful_rolling_summary(&existing.summary) => {}
                _ => {
                    used_fallback = true;
                    by_chapter.insert(fallback_summary.chapter_index, fallback_summary);
                }
            }
        }
        update.chapter_summaries = by_chapter.into_values().collect();
        update
            .chapter_summaries
            .sort_by_key(|summary| summary.chapter_index);
    }
    (
        update,
        if used_fallback {
            RollingUpdateQuality::DeterministicFallback
        } else {
            RollingUpdateQuality::Model
        },
    )
}

fn push_unique_capped(
    values: &mut Vec<String>,
    incoming: impl IntoIterator<Item = String>,
    cap: usize,
) {
    for item in incoming {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !values.iter().any(|v| v == trimmed) {
            values.push(trimmed.to_string());
        }
    }
    if values.len() > cap {
        let drop_count = values.len() - cap;
        values.drain(0..drop_count);
    }
}

fn update_rolling_memory(memory: &mut RollingMemory, update: RollingUpdate) {
    for summary in update.chapter_summaries {
        if !memory.processed_chapters.contains(&summary.chapter_index) {
            memory.processed_chapters.push(summary.chapter_index);
        }
        if let Some(existing) = memory
            .chapter_summaries
            .iter_mut()
            .find(|s| s.chapter_index == summary.chapter_index)
        {
            *existing = summary;
        } else {
            memory.chapter_summaries.push(summary);
        }
    }
    memory.processed_chapters.sort_unstable();
    memory.chapter_summaries.sort_by_key(|s| s.chapter_index);
    if memory.chapter_summaries.len() > 80 {
        let drop_count = memory.chapter_summaries.len() - 80;
        memory.chapter_summaries.drain(0..drop_count);
    }
    push_unique_capped(
        &mut memory.style_observations,
        update.style_observations,
        80,
    );
    push_unique_capped(&mut memory.local_techniques, update.local_techniques, 120);
    push_unique_capped(&mut memory.state_changes, update.state_changes, 120);
    push_unique_capped(&mut memory.open_questions, update.open_questions, 60);
    memory.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
}

fn build_style_summary_source(
    thin_read: &ThinReadSummary,
    rolling_memory: &RollingMemory,
    all_kb_entries: &[(String, Vec<SkillKBEntry>)],
) -> String {
    let mut lines = vec![
        "## Stage 1 Thin Read".into(),
        thin_read_to_prompt(thin_read),
        "\n## Stage 2 Rolling Memory".into(),
        rolling_memory_to_prompt(rolling_memory),
        "\n## Stage 4 KB Candidate Samples (sampled by dimension, not first 50 only)".into(),
    ];
    for (dim_id, entries) in all_kb_entries {
        lines.push(format!("### {}", dim_id));
        for entry in entries.iter().take(16) {
            let examples = entry
                .exemplary_passages
                .iter()
                .take(2)
                .map(|passage| {
                    format!(
                        "ch{}「{}」=>{}",
                        passage.chapter,
                        truncate_chars(&passage.text, 90),
                        truncate_chars(&passage.technique_notes, 80)
                    )
                })
                .collect::<Vec<_>>()
                .join(" || ");
            lines.push(format!(
                "- [{}] {}: {} | scenes: {} | execution: {} | source chapters {:?} | examples: {}",
                entry.dimension,
                entry.name,
                entry.description,
                entry.applicable_scenes.join(", "),
                entry.execution_instruction_template,
                entry.source_chapters,
                examples
            ));
        }
    }
    lines.join("\n")
}

fn module_from_entry(entry: &SkillKBEntry) -> SkillSummaryModule {
    SkillSummaryModule {
        title: truncate_chars(&entry.name, 60),
        principles: vec![truncate_chars(&entry.description, 160)]
            .into_iter()
            .filter(|item| !item.trim().is_empty())
            .collect(),
        execution_rules: vec![truncate_chars(&entry.execution_instruction_template, 220)]
            .into_iter()
            .filter(|item| !item.trim().is_empty())
            .collect(),
        source_chapters: entry.source_chapters.clone(),
    }
}

fn top_entries_for_dimension(
    all_kb_entries: &[(String, Vec<SkillKBEntry>)],
    dimension: &str,
    limit: usize,
) -> Vec<SkillKBEntry> {
    let mut entries = all_kb_entries
        .iter()
        .filter(|(dim_id, _)| dim_id == dimension)
        .flat_map(|(_, entries)| entries.clone())
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| {
        b.quality_score
            .partial_cmp(&a.quality_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.source_chapters.len().cmp(&a.source_chapters.len()))
    });
    entries.truncate(limit);
    entries
}

fn deterministic_global_skill_summary(
    thin_read: &ThinReadSummary,
    rolling_memory: &RollingMemory,
    all_kb_entries: &[(String, Vec<SkillKBEntry>)],
) -> SkillSummary {
    let all_entries = all_kb_entries
        .iter()
        .flat_map(|(_, entries)| entries.iter())
        .collect::<Vec<_>>();
    let mut summary = SkillSummary {
        schema_version: 3,
        overall_style: if thin_read.style_draft.is_empty() {
            rolling_memory
                .style_observations
                .iter()
                .take(4)
                .cloned()
                .collect::<Vec<_>>()
                .join(" | ")
        } else {
            thin_read.style_draft.join(" | ")
        },
        core_characteristics: thin_read
            .style_draft
            .iter()
            .chain(rolling_memory.style_observations.iter())
            .take(8)
            .cloned()
            .collect(),
        strengths: rolling_memory
            .local_techniques
            .iter()
            .take(6)
            .cloned()
            .collect(),
        suitable_genres: thin_read
            .genre_selling_points
            .iter()
            .take(6)
            .cloned()
            .collect(),
        ..Default::default()
    };

    summary.style_portrait = thin_read
        .style_draft
        .iter()
        .chain(rolling_memory.style_observations.iter())
        .chain(all_entries.iter().map(|entry| &entry.description))
        .take(10)
        .map(|item| truncate_chars(item, 140))
        .filter(|item| !item.trim().is_empty())
        .collect();
    summary.pacing_model = top_entries_for_dimension(all_kb_entries, "pacing_rhythm", 6)
        .into_iter()
        .map(|entry| entry.execution_instruction_template)
        .collect();
    summary.sentence_rhythm = top_entries_for_dimension(all_kb_entries, "pacing_rhythm", 4)
        .into_iter()
        .map(|entry| {
            format!(
                "句式节奏迁移：{}",
                truncate_chars(&entry.execution_instruction_template, 180)
            )
        })
        .collect();
    summary.paragraph_texture = top_entries_for_dimension(all_kb_entries, "scene_setting", 4)
        .into_iter()
        .map(|entry| {
            format!(
                "段落/场景颗粒度：{}",
                truncate_chars(&entry.execution_instruction_template, 180)
            )
        })
        .collect();
    summary.narrative_distance = top_entries_for_dimension(all_kb_entries, "narrative_voice", 4)
        .into_iter()
        .map(|entry| {
            format!(
                "叙述距离：{}",
                truncate_chars(&entry.execution_instruction_template, 180)
            )
        })
        .collect();
    summary.emotion_modules = top_entries_for_dimension(all_kb_entries, "emotional_rendering", 5)
        .iter()
        .map(module_from_entry)
        .collect();
    summary.character_methods =
        top_entries_for_dimension(all_kb_entries, "character_description", 5)
            .iter()
            .map(module_from_entry)
            .collect();
    summary.dialogue_methods = top_entries_for_dimension(all_kb_entries, "dialogue_style", 5)
        .iter()
        .map(module_from_entry)
        .collect();
    summary.dialogue_fingerprint = top_entries_for_dimension(all_kb_entries, "dialogue_style", 4)
        .into_iter()
        .map(|entry| {
            format!(
                "对白指纹：{}",
                truncate_chars(&entry.execution_instruction_template, 180)
            )
        })
        .collect();
    summary.ending_hook_model = top_entries_for_dimension(all_kb_entries, "foreshadowing", 6)
        .into_iter()
        .map(|entry| entry.execution_instruction_template)
        .collect();
    summary.scene_entry_exit = top_entries_for_dimension(all_kb_entries, "scene_setting", 4)
        .into_iter()
        .map(|entry| {
            format!(
                "场景进出：{}",
                truncate_chars(&entry.execution_instruction_template, 180)
            )
        })
        .collect();
    summary.transition_formulas =
        top_entries_for_dimension(all_kb_entries, "transition_technique", 4)
            .into_iter()
            .map(|entry| {
                format!(
                    "转场公式：{}",
                    truncate_chars(&entry.execution_instruction_template, 180)
                )
            })
            .collect();
    summary.banned_writing_patterns = vec![
        "Do not restate technique criticism; translate it into chapter actions, viewpoint, pacing, and emotional movement.".into(),
        "Do not invent setting or style claims that cannot be traced to stage artifacts or source chapters.".into(),
        "Do not treat a one-off chapter device as a stable whole-book style pattern.".into(),
    ];
    fill_summary_micro_style_from_entries(&mut summary, &all_entries);
    summary
}

fn merge_skill_summary_with_fallback(
    mut summary: SkillSummary,
    fallback: SkillSummary,
) -> SkillSummary {
    if summary.schema_version == 0 {
        summary.schema_version = fallback.schema_version.max(3);
    } else if summary.schema_version < 3 {
        summary.schema_version = 3;
    }
    if summary.overall_style.trim().is_empty() {
        summary.overall_style = fallback.overall_style;
    }
    if summary.core_characteristics.is_empty() {
        summary.core_characteristics = fallback.core_characteristics;
    }
    if summary.strengths.is_empty() {
        summary.strengths = fallback.strengths;
    }
    if summary.suitable_genres.is_empty() {
        summary.suitable_genres = fallback.suitable_genres;
    }
    if summary.style_portrait.is_empty() {
        summary.style_portrait = fallback.style_portrait;
    }
    if summary.pacing_model.is_empty() {
        summary.pacing_model = fallback.pacing_model;
    }
    if summary.emotion_modules.is_empty() {
        summary.emotion_modules = fallback.emotion_modules;
    }
    if summary.character_methods.is_empty() {
        summary.character_methods = fallback.character_methods;
    }
    if summary.dialogue_methods.is_empty() {
        summary.dialogue_methods = fallback.dialogue_methods;
    }
    if summary.ending_hook_model.is_empty() {
        summary.ending_hook_model = fallback.ending_hook_model;
    }
    if summary.banned_writing_patterns.is_empty() {
        summary.banned_writing_patterns = fallback.banned_writing_patterns;
    }
    if summary.sentence_rhythm.is_empty() {
        summary.sentence_rhythm = fallback.sentence_rhythm;
    }
    if summary.paragraph_texture.is_empty() {
        summary.paragraph_texture = fallback.paragraph_texture;
    }
    if summary.punctuation_habits.is_empty() {
        summary.punctuation_habits = fallback.punctuation_habits;
    }
    if summary.diction_lexicon.is_empty() {
        summary.diction_lexicon = fallback.diction_lexicon;
    }
    if summary.imagery_motifs.is_empty() {
        summary.imagery_motifs = fallback.imagery_motifs;
    }
    if summary.narrative_distance.is_empty() {
        summary.narrative_distance = fallback.narrative_distance;
    }
    if summary.dialogue_fingerprint.is_empty() {
        summary.dialogue_fingerprint = fallback.dialogue_fingerprint;
    }
    if summary.scene_entry_exit.is_empty() {
        summary.scene_entry_exit = fallback.scene_entry_exit;
    }
    if summary.transition_formulas.is_empty() {
        summary.transition_formulas = fallback.transition_formulas;
    }
    if summary.prose_do_rules.is_empty() {
        summary.prose_do_rules = fallback.prose_do_rules;
    }
    if summary.prose_avoid_rules.is_empty() {
        summary.prose_avoid_rules = fallback.prose_avoid_rules;
    }
    if summary.micro_examples.is_empty() {
        summary.micro_examples = fallback.micro_examples;
    }
    summary
}

/// Read all KB entries across all dimension categories for a skill
pub fn read_all_skill_kb_entries(skill_dir: &Path) -> Vec<SkillKBEntry> {
    let mut all = Vec::new();
    for dim_id in ALL_DIMENSION_IDS {
        all.extend(read_skill_kb(skill_dir, dim_id));
    }
    all
}

const ALL_DIMENSION_IDS: &[&str] = &[
    "narrative_voice",
    "character_description",
    "dialogue_style",
    "scene_setting",
    "pacing_rhythm",
    "emotional_rendering",
    "action_combat",
    "foreshadowing",
    "transition_technique",
    "thematic_expression",
];

// ============================================================
// Default Dimensions
// ============================================================

fn default_dimensions() -> Vec<AnalysisDimension> {
    vec![
        AnalysisDimension {
            id: "narrative_voice".into(),
            name: "叙事语气".into(),
            prompt_template: PROMPT_NARRATIVE_VOICE.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "character_description".into(),
            name: "角色刻画".into(),
            prompt_template: PROMPT_CHARACTER_DESCRIPTION.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "dialogue_style".into(),
            name: "对话风格".into(),
            prompt_template: PROMPT_DIALOGUE_STYLE.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "scene_setting".into(),
            name: "场景构建".into(),
            prompt_template: PROMPT_SCENE_SETTING.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "pacing_rhythm".into(),
            name: "节奏把控".into(),
            prompt_template: PROMPT_PACING_RHYTHM.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "emotional_rendering".into(),
            name: "情感渲染".into(),
            prompt_template: PROMPT_EMOTIONAL_RENDERING.into(),
            weight: 1.0,
        },
        AnalysisDimension {
            id: "action_combat".into(),
            name: "动作/战斗".into(),
            prompt_template: PROMPT_ACTION_COMBAT.into(),
            weight: 0.8,
        },
        AnalysisDimension {
            id: "foreshadowing".into(),
            name: "伏笔技巧".into(),
            prompt_template: PROMPT_FORESHADOWING.into(),
            weight: 0.9,
        },
        AnalysisDimension {
            id: "transition_technique".into(),
            name: "转场手法".into(),
            prompt_template: PROMPT_TRANSITION_TECHNIQUE.into(),
            weight: 0.8,
        },
        AnalysisDimension {
            id: "thematic_expression".into(),
            name: "主题表达".into(),
            prompt_template: PROMPT_THEMATIC_EXPRESSION.into(),
            weight: 0.9,
        },
    ]
}

// ============================================================
// Prompt Templates
// ============================================================

const PROMPT_NARRATIVE_VOICE: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**叙事语气**特征。

重点关注：
- 叙事视角（第一/第三人称、全知/限知）
- 语气风格（冷峻、幽默、抒情、口语化等）
- 视角切换技巧
- 信息披露策略（如何控制读者知道的信息量）
- 叙述距离（亲近/疏离）

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称（如：冷峻旁观者视角）",
      "description": "详细描述该写作技巧",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "该段落的上下文说明",
          "technique_notes": "为什么这段值得学习"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景1", "适用场景2"],
      "quality_score": 0.0到1.0的评分
    }
  ]
}"#;

const PROMPT_CHARACTER_DESCRIPTION: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**角色刻画**技巧。

重点关注：
- 外貌描写手法（直接/间接、细节选取）
- 性格展现方式（行为/对话/内心）
- 出场方式设计
- Show don't tell 技巧
- 人物弧光暗示

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_DIALOGUE_STYLE: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**对话风格**。

重点关注：
- 对话节奏（长短交替、停顿运用）
- 个性化语言（不同角色的语言特征）
- 潜台词运用
- 对话的功能性（推动情节/展现性格/传递信息）
- 对话标签的使用

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_SCENE_SETTING: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**场景构建**技巧。

重点关注：
- 环境描写手法
- 氛围营造技巧
- 五感运用（视、听、嗅、味、触）
- 环境与情节/情感的互动
- 空间感的建立

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_PACING_RHYTHM: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**节奏把控**技巧。

重点关注：
- 长短句交替节奏
- 段落结构安排
- 紧张/舒缓节奏的切换
- 信息密度控制
- 高潮与低谷的节奏设计

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_EMOTIONAL_RENDERING: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**情感渲染**技巧。

重点关注：
- 情绪传达方式（直接/间接）
- 共情手法
- 情感递进层次
- 情绪与环境的呼应
- 克制与爆发的平衡

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_ACTION_COMBAT: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**动作/战斗**描写技巧。

重点关注：
- 打斗场景的节奏控制
- 动作描写的精确度和画面感
- 力量对比的呈现
- 战斗中穿插的心理描写
- 招式/技能的文学化表达

如果章节中没有明显的动作/战斗场景，请分析其他类型的动态描写。

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_FORESHADOWING: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**伏笔技巧**。

重点关注：
- 伏笔埋设方式（自然融入/刻意暗示）
- 呼应手法
- 悬念制造技巧
- 线索密度控制
- 读者期待的管理

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_TRANSITION_TECHNIQUE: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**转场手法**。

重点关注：
- 场景转换方式
- 时间跳跃处理
- 视角切换的过渡
- 章节首尾的衔接
- 平行叙事的编织

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_THEMATIC_EXPRESSION: &str = r#"你是一位专业的文学评论家。请分析以下小说章节的**主题表达**技巧。

重点关注：
- 主题融入叙事的方式
- 象征与隐喻的运用
- 主题的多层次呈现
- 避免说教的技巧
- 主题与情节的有机结合

请输出JSON格式：
{
  "patterns": [
    {
      "name": "模式名称",
      "description": "详细描述",
      "exemplary_passages": [
        {
          "text": "原文摘录（100-300字）",
          "chapter": 章节序号,
          "context": "上下文说明",
          "technique_notes": "技巧点评"
        }
      ],
      "frequency": "高/中/低",
      "applicable_scenes": ["适用场景"],
      "quality_score": 0.0到1.0
    }
  ]
}"#;

const PROMPT_SYNTHESIS: &str = r#"你是一位专业的文学评论家。以下是从一部小说中按维度「{dimension}」提取的多批次写作模式分析结果。

请合并相似的模式，去除重复，保留最有价值的技巧。为每个保留的模式打出质量评分(0.0-1.0)。

输出JSON格式：
{
  "patterns": [
    {
      "name": "合并后的模式名称",
      "description": "综合描述",
      "exemplary_passages": [选取最佳的2-3段范文],
      "source_chapters": [来源章节序号],
      "frequency": "高/中/低",
      "applicable_scenes": ["场景"],
      "execution_instruction_template": "给写作模型的本章可执行指令模板",
      "quality_score": 0.0到1.0
    }
  ]
}

以下是原始分析数据：
"#;

/// Build a unified prompt that asks the LLM to analyze ALL selected dimensions in one call.
fn build_unified_analysis_prompt(dimensions: &[AnalysisDimension]) -> String {
    let dim_descriptions: Vec<String> = dimensions
        .iter()
        .enumerate()
        .map(|(i, d)| {
            // Extract the focus points from the original prompt template
            let focus = d
                .prompt_template
                .lines()
                .skip_while(|l| !l.contains("重点关注"))
                .skip(1)
                .take_while(|l| !l.contains("请输出"))
                .collect::<Vec<_>>()
                .join("\n");
            format!("{}. **{}** (id: `{}`)\n{}", i + 1, d.name, d.id, focus)
        })
        .collect();

    format!(
        r#"你是一位专业的文学评论家和写作技巧研究者。请全面分析以下小说章节，同时从以下所有维度提取写作技巧和模式。

## 分析维度

{}

## 输出要求

请输出JSON格式，按维度分组：
{{
  "dimensions": {{
    "<dimension_id>": {{
      "patterns": [
        {{
          "name": "模式名称（简洁、有辨识度）",
          "description": "详细描述该写作技巧，包括何时使用、效果如何",
          "exemplary_passages": [
            {{
              "text": "原文摘录（80-180字，展示该技巧即可，禁止长段搬运）",
              "chapter": 章节序号(数字),
              "context": "该段落的上下文和场景说明",
              "technique_notes": "为什么这段是该技巧的好范例"
            }}
          ],
          "frequency": "高/中/低（该技巧在这批章节中出现的频率）",
          "applicable_scenes": ["适用场景1", "适用场景2"],
          "source_chapters": [来源章节序号，必须来自范文摘录或章节边界],
          "execution_instruction_template": "面向后续写作的本章执行指令，例如：本章若要实现某效果，应如何安排视角、句式、节奏、情绪推进；不要写成泛泛评价。",
          "quality_score": 0.0到1.0（该技巧的精妙程度和可复用价值）
        }}
      ]
    }}
  }}
}}

## 分析要求
- 每个维度提取2-5个最有价值的模式，优先挑选独特、有学习价值的技巧
- 本任务的核心是“学习文笔和写法”，剧情摘要只作为定位依据；不要把人物设定、剧情复述当成 Skill 成果
- 优先抽取句式节奏、断句/段落习惯、标点密度、对白来回、场景铺陈、情绪递进、爽点/转折落点、章尾钩子等可复用写法
- 必须关注“微观文笔指纹”：平均句长/长短句交替、段落大小和留白、逗号/句号/问号/叹号/省略号习惯、常用动词/名词/意象、叙述距离、对白标签和沉默停顿
- 任何技巧都要能转成正文写法，例如“用三个短动作推进压迫感”“每个对白回合后接一个可见动作”“章尾停在物件状态变化上”，不要只写“节奏紧凑”“描写细腻”
- 范文摘录要服务于写法学习：摘出最能体现句法、节奏、意象、对白或情绪技法的短段，并说明如何迁移到后续写作
- 每个 execution_instruction_template 必须写成“写作时如何执行”的具体规则，包含视角、句长、段落、情绪推进或对白策略，禁止泛泛评价
- 记录风险写法：若发现模板腔、注水复述、机械解释、人物口吻混乱、段落过长等问题，请在相关模式描述中明确“避免方式”
- 范文摘录必须是原文中的实际文字，不要编造
- 范文摘录每段不超过180字，优先存锚点和技法说明，不要整段搬运长文本
- 每个模式必须给出本章执行指令模板，供写作模型直接照着执行
- 不同维度的分析结果应互不重叠
- 如果某个维度在当前章节中没有明显特征，该维度可以返回空数组
- 重质量轻数量，宁可少提取也不要凑数"#,
        dim_descriptions.join("\n\n")
    )
}

fn build_analysis_prompt_for_mode(
    dimensions: &[AnalysisDimension],
    analysis_mode: &str,
    thin_read: Option<&ThinReadSummary>,
    rolling_context: &str,
) -> String {
    let mut prompt = build_unified_analysis_prompt(dimensions);
    if analysis_mode == ANALYSIS_MODE_COHERENT_SERIAL {
        prompt.push_str(
            r#"

## 连贯读文附加要求

- 你正在按章节顺序读完整本书，必须参考 rolling context，避免把单章技巧误判为全书风格。
- rolling_update 的 style_observations/local_techniques 必须记录可延续的文笔证据，例如句长变化、段落颗粒度、对白密度、标点停顿、意象复现、叙述距离；不要写“本章具体情节以源章节为准”这类占位摘要。
- 不确定的人物、设定、因果关系写入 open_questions，不要补设定。
- 除了 dimensions 外，必须额外输出 rolling_update，用于下一批章节继续阅读。

额外 JSON 字段：
"rolling_update": {
  "chapter_summaries": [{"chapter": 1, "title": "章节标题", "summary": "本章摘要", "mood": "情绪/节奏"}],
  "style_observations": ["可复用的风格观察"],
  "local_techniques": ["局部技巧"],
  "state_changes": ["明确发生的状态变化"],
  "open_questions": ["仍待确认的缺口"]
}
"#,
        );
        if let Some(summary) = thin_read {
            prompt.push_str("\n\n## Stage 1 全书薄读\n");
            prompt.push_str(&thin_read_to_prompt(summary));
        }
        if !rolling_context.trim().is_empty() {
            prompt.push_str("\n\n## Rolling Context\n");
            prompt.push_str(rolling_context);
        }
    }
    prompt
}

const PROMPT_STYLE_SUMMARY: &str = r#"You are designing a long-form fiction writing skill. Build Stage 3 global synthesis from Stage 1 thin read, Stage 2 rolling memory, and Stage 4 source-anchored skill KB.

Rules:
- Use only the provided stage artifacts and source chapters. Do not invent canon, style, or facts.
- Produce executable writing methods, not generic literary criticism.
- Treat prose imitation as micro-craft, not plot retelling: extract sentence rhythm, paragraph shape, punctuation, diction, imagery, narrative distance, dialogue fingerprint, scene entry/exit, transitions, and short transferable examples.
- Every module must help later chapter generation: viewpoint, sentence texture, pacing, emotional movement, character shaping, dialogue, ending hooks, and banned patterns.
- Micro examples must be short source excerpts. Use them as style anchors and explain how to transfer the writing method without copying plot, names, or setting.
- prose_do_rules and prose_avoid_rules must be direct commands a writing model can follow while drafting the next chapter.
- If evidence is insufficient, keep the field short instead of fabricating.

Return only a JSON object:
{
  "schema_version": 3,
  "overall_style": "About 200 Chinese characters or equivalent concise prose.",
  "core_characteristics": ["stable characteristic"],
  "strengths": ["writing strength"],
  "suitable_genres": ["suitable genre"],
  "style_portrait": ["stable style portrait as executable observation"],
  "pacing_model": ["when to accelerate, pause, cut, or transition"],
  "sentence_rhythm": ["sentence length mix, pause placement, cadence rule"],
  "paragraph_texture": ["paragraph size, blank-line rhythm, scene/action/dialogue grouping"],
  "punctuation_habits": ["comma/period/question/exclamation/ellipsis usage rule"],
  "diction_lexicon": ["recurring word-feel, register, verb/noun preference; do not force keywords"],
  "imagery_motifs": ["recurring image pools or sensory motifs and how to reuse them"],
  "narrative_distance": ["how close the narration stays to character perception/judgment"],
  "dialogue_fingerprint": ["turn length, subtext, tags, silence, interruption, character voice"],
  "scene_entry_exit": ["how scenes open and close"],
  "transition_formulas": ["how time, space, viewpoint, or action transitions are handled"],
  "prose_do_rules": ["direct drafting command"],
  "prose_avoid_rules": ["direct negative command"],
  "micro_examples": [{"text":"short source excerpt <=120 chars","technique":"what to learn","transfer_rule":"how to transfer without copying facts","source_chapter":1}],
  "emotion_modules": [{"title":"module name","principles":["principle"],"execution_rules":["rule"],"source_chapters":[1]}],
  "character_methods": [{"title":"method name","principles":["principle"],"execution_rules":["rule"],"source_chapters":[1]}],
  "dialogue_methods": [{"title":"method name","principles":["principle"],"execution_rules":["rule"],"source_chapters":[1]}],
  "ending_hook_model": ["ending-hook model"],
  "banned_writing_patterns": ["banned or risky writing pattern"]
}

Analysis data:
"#;

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated = text.chars().take(max_chars).collect::<String>();
    truncated.push('…');
    truncated
}

fn normalize_exemplary_passage(passage: ExemplaryPassage) -> ExemplaryPassage {
    ExemplaryPassage {
        text: truncate_chars(passage.text.trim(), 180),
        context: truncate_chars(passage.context.trim(), 120),
        technique_notes: truncate_chars(passage.technique_notes.trim(), 160),
        ..passage
    }
}

fn default_execution_instruction_template(
    name: &str,
    description: &str,
    scenes: &[String],
) -> String {
    let scene_hint = if scenes.is_empty() {
        "适用场景".to_string()
    } else {
        scenes.join("、")
    };
    format!(
        "本章如需要「{}」，请在{}中落实：先明确叙事目的，再选择视角、节奏、细节密度和情绪推进；避免只复述技巧评价。参考要点：{}",
        name,
        scene_hint,
        truncate_chars(description, 120)
    )
}

fn source_chapters_for_pattern(pattern: &ExtractedPattern) -> Vec<usize> {
    let mut chapters = pattern.source_chapters.clone();
    chapters.extend(
        pattern
            .exemplary_passages
            .iter()
            .filter_map(|p| (p.chapter > 0).then_some(p.chapter)),
    );
    chapters.sort_unstable();
    chapters.dedup();
    chapters
}

/// Parse patterns array from a JSON value (used for both per-dimension and unified results)
fn parse_patterns_from_json(dim_data: &serde_json::Value) -> Vec<ExtractedPattern> {
    let arr = match dim_data.get("patterns").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|p| {
            let name = p["name"].as_str().unwrap_or("").to_string();
            if name.is_empty() {
                return None;
            }
            let mut exemplary = Vec::new();
            if let Some(passages) = p["exemplary_passages"].as_array() {
                for ep in passages {
                    exemplary.push(normalize_exemplary_passage(ExemplaryPassage {
                        text: ep["text"].as_str().unwrap_or("").to_string(),
                        chapter: ep["chapter"].as_u64().unwrap_or(0) as usize,
                        context: ep["context"].as_str().unwrap_or("").to_string(),
                        technique_notes: ep["technique_notes"].as_str().unwrap_or("").to_string(),
                    }));
                }
            }
            let applicable_scenes: Vec<String> = p["applicable_scenes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let source_chapters: Vec<usize> = p["source_chapters"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_u64().map(|n| n as usize))
                        .filter(|n| *n > 0)
                        .collect()
                })
                .unwrap_or_default();
            let description = p["description"].as_str().unwrap_or("").to_string();
            let instruction = p["execution_instruction_template"]
                .as_str()
                .map(|s| truncate_chars(s.trim(), 300))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    default_execution_instruction_template(&name, &description, &applicable_scenes)
                });
            Some(ExtractedPattern {
                name,
                description,
                exemplary_passages: exemplary,
                source_chapters,
                frequency: p["frequency"].as_str().unwrap_or("中").to_string(),
                applicable_scenes,
                execution_instruction_template: instruction,
                quality_score: p["quality_score"].as_f64().unwrap_or(0.5),
            })
        })
        .collect()
}

// ============================================================
// Global analysis state store (for progress tracking / cancellation)
// ============================================================

use std::sync::OnceLock;
static ANALYSIS_STATES: OnceLock<tokio::sync::Mutex<HashMap<String, Arc<Mutex<AnalysisState>>>>> =
    OnceLock::new();

fn get_analysis_states() -> &'static tokio::sync::Mutex<HashMap<String, Arc<Mutex<AnalysisState>>>>
{
    ANALYSIS_STATES.get_or_init(|| tokio::sync::Mutex::new(HashMap::new()))
}

// ============================================================
// Phase 1: CRUD Commands
// ============================================================

#[tauri::command]
pub async fn list_skills(app: tauri::AppHandle) -> Result<Vec<SkillMeta>, String> {
    let skills_dir = get_skills_dir(&app)?;
    if !skills_dir.exists() {
        return Ok(Vec::new());
    }
    let mut skills = Vec::new();
    let entries = std::fs::read_dir(&skills_dir).map_err(|e| format!("读取技能目录失败: {}", e))?;
    for entry in entries.flatten() {
        if entry.path().is_dir() {
            if let Ok(meta) = read_skill_meta(&entry.path()) {
                skills.push(meta);
            }
        }
    }
    skills.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(skills)
}

#[tauri::command]
pub async fn get_skill(app: tauri::AppHandle, skill_id: String) -> Result<SkillMeta, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    read_skill_meta(&skill_dir)
}

#[tauri::command]
pub async fn create_skill(
    app: tauri::AppHandle,
    name: String,
    description: String,
    tags: Option<Vec<String>>,
) -> Result<SkillMeta, String> {
    let id = Uuid::new_v4().to_string();
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let skill_dir = get_skill_dir(&app, &id)?;
    std::fs::create_dir_all(&skill_dir).map_err(|e| format!("创建技能目录失败: {}", e))?;
    std::fs::create_dir_all(skill_dir.join("knowledge"))
        .map_err(|e| format!("创建知识目录失败: {}", e))?;
    std::fs::create_dir_all(skill_dir.join("novels"))
        .map_err(|e| format!("创建小说目录失败: {}", e))?;

    let meta = SkillMeta {
        id,
        name,
        description,
        source_novels: Vec::new(),
        created_at: now.clone(),
        updated_at: now,
        status: "draft".into(),
        analysis_config: AnalysisConfig::default(),
        dimensions: Vec::new(),
        tags: tags.unwrap_or_default(),
        capability_scores: HashMap::new(),
    };
    write_skill_meta(&skill_dir, &meta)?;
    Ok(meta)
}

#[tauri::command]
pub async fn update_skill(
    app: tauri::AppHandle,
    skill_id: String,
    name: Option<String>,
    description: Option<String>,
    tags: Option<Vec<String>>,
) -> Result<SkillMeta, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let mut meta = read_skill_meta(&skill_dir)?;
    if let Some(n) = name {
        meta.name = n;
    }
    if let Some(d) = description {
        meta.description = d;
    }
    if let Some(t) = tags {
        meta.tags = t;
    }
    meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    write_skill_meta(&skill_dir, &meta)?;
    Ok(meta)
}

/// 确保当前小说项目拥有一个可持续沉淀的独立风格 skill。
#[tauri::command]
pub async fn ensure_project_style_skill(
    app: tauri::AppHandle,
    project_path: String,
    project_title: Option<String>,
) -> Result<ProjectStyleSkillResult, String> {
    let id = project_style_skill_id(&project_path);
    let skill_dir = get_skill_dir(&app, &id)?;
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let title = project_title
        .as_deref()
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .unwrap_or("当前小说");
    let project_theme = read_project_theme(&project_path);

    if skill_dir.exists() {
        let mut meta = read_skill_meta(&skill_dir)?;
        let mut changed = false;
        if meta.status != "ready" {
            meta.status = "ready".into();
            changed = true;
        }
        if enrich_project_style_summary_from_theme(&skill_dir, title, project_theme.as_ref())? {
            meta.capability_scores
                .insert("project_bible_alignment".into(), 0.86);
            changed = true;
        }
        if changed {
            meta.updated_at = now;
            write_skill_meta(&skill_dir, &meta)?;
        }
        return Ok(ProjectStyleSkillResult {
            skill: meta,
            created: false,
        });
    }

    std::fs::create_dir_all(&skill_dir)
        .map_err(|e| format!("创建项目风格 skill 目录失败: {}", e))?;
    std::fs::create_dir_all(skill_dir.join("knowledge"))
        .map_err(|e| format!("创建项目风格知识目录失败: {}", e))?;
    std::fs::create_dir_all(skill_dir.join("novels"))
        .map_err(|e| format!("创建项目风格小说目录失败: {}", e))?;

    let mut capability_scores = HashMap::new();
    capability_scores.insert("project_style_consistency".into(), 0.85);
    if project_theme.is_some() {
        capability_scores.insert("project_bible_alignment".into(), 0.86);
    }
    let meta = SkillMeta {
        id,
        name: format!("《{}》本书风格", title),
        description: "随本书已保存章节自动沉淀的独立风格 skill，用于统一后续章节的叙事口吻、节奏、对白和章尾处理。".into(),
        source_novels: Vec::new(),
        created_at: now.clone(),
        updated_at: now,
        status: "ready".into(),
        analysis_config: AnalysisConfig::default(),
        dimensions: vec!["narrative_voice".into(), "dialogue_style".into(), "pacing".into()],
        tags: vec!["project_style".into(), "auto_evolving".into()],
        capability_scores,
    };
    write_skill_meta(&skill_dir, &meta)?;
    write_skill_summary(
        &skill_dir,
        &default_project_style_summary(title, project_theme.as_ref()),
    )?;
    Ok(ProjectStyleSkillResult {
        skill: meta,
        created: true,
    })
}

/// 将已确认章节沉淀为项目风格 skill 条目，供后续章节检索使用。
#[tauri::command]
pub async fn append_project_style_sample(
    app: tauri::AppHandle,
    project_path: String,
    project_title: Option<String>,
    chapter_title: String,
    chapter_index: Option<usize>,
    content: String,
) -> Result<ProjectStyleSampleResult, String> {
    let result =
        ensure_project_style_skill(app.clone(), project_path.clone(), project_title).await?;
    let skill_dir = get_skill_dir(&app, &result.skill.id)?;
    let category = "narrative_voice".to_string();
    let content = content.trim();
    if content.is_empty() {
        return Err("正文为空，无法沉淀项目风格。".into());
    }

    let chapter_no = chapter_index.unwrap_or(0);
    let entry_id = project_sample_id(&project_path, &chapter_title, chapter_no, content);
    let mut entries = read_skill_kb(&skill_dir, &category);
    if let Some(existing) = entries.iter().find(|entry| entry.id == entry_id) {
        return Ok(ProjectStyleSampleResult {
            skill: result.skill,
            entry: Some(existing.clone()),
            created: false,
            skipped: true,
            reason: "duplicate".into(),
            similarity: Some(1.0),
        });
    }

    let similarity = best_project_style_similarity(content, &entries);
    const PROJECT_STYLE_SIMILARITY_SKIP_THRESHOLD: f64 = 0.92;
    if matches!(similarity, Some(score) if score >= PROJECT_STYLE_SIMILARITY_SKIP_THRESHOLD) {
        return Ok(ProjectStyleSampleResult {
            skill: result.skill,
            entry: None,
            created: false,
            skipped: true,
            reason: "similar_style".into(),
            similarity,
        });
    }

    let sample = compact_text_sample(content, 420);
    let chapter_label = if chapter_no > 0 {
        format!("第{}章", chapter_no)
    } else {
        "当前章节".into()
    };
    let description = format!(
        "来自本书已确认章节{}《{}》的风格样本：沉淀叙事口吻、句长节奏、场景推进、对白密度与章尾处理，用于后续章节保持本书统一风格。",
        chapter_label,
        chapter_title
    );
    let entry = SkillKBEntry {
        id: entry_id,
        category: category.clone(),
        name: format!("本书风格样本：{}", chapter_title),
        description: description.clone(),
        exemplary_passages: vec![ExemplaryPassage {
            text: sample,
            chapter: chapter_no,
            context: "当前项目已保存正文".into(),
            technique_notes: "后续写作应优先延续此样本体现的叙事口吻、节奏密度、对白习惯和情绪推进方式。".into(),
        }],
        source_novel_id: project_style_skill_id(&project_path),
        source_chapters: if chapter_no > 0 { vec![chapter_no] } else { Vec::new() },
        dimension: "narrative_voice".into(),
        applicable_scenes: vec!["本书正文续写".into(), "风格统一".into(), "章节润色".into()],
        execution_instruction_template: format!(
            "本章写作时优先保持《{}》已确认章节的风格连续性：沿用相近的句长、镜头切换、对白密度和情绪推进；如果外部 skill 与本书风格冲突，以本书风格为准。",
            result.skill.name
        ),
        tags: vec!["project_style".into(), "auto_sample".into(), chapter_title.clone()],
        quality_score: 0.92,
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    };

    entries.push(entry.clone());
    if entries.len() > 80 {
        let overflow = entries.len() - 80;
        entries.drain(0..overflow);
    }
    write_skill_kb(&skill_dir, &category, &entries)?;
    let _ = refresh_generated_skill_indexes(&skill_dir);

    let mut meta = read_skill_meta(&skill_dir)?;
    meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    meta.capability_scores
        .insert("project_style_consistency".into(), 0.85);
    write_skill_meta(&skill_dir, &meta)?;

    Ok(ProjectStyleSampleResult {
        skill: meta,
        entry: Some(entry),
        created: true,
        skipped: false,
        reason: similarity
            .map(|score| {
                if score < 0.72 {
                    "style_drift"
                } else {
                    "new_style_variation"
                }
            })
            .unwrap_or("first_style_sample")
            .into(),
        similarity,
    })
}

#[tauri::command]
pub async fn delete_skill(
    app: tauri::AppHandle,
    skill_id: String,
) -> Result<GenericResult, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    if skill_dir.exists() {
        std::fs::remove_dir_all(&skill_dir).map_err(|e| format!("删除技能失败: {}", e))?;
    }
    Ok(GenericResult {
        success: true,
        data: None,
        error: None,
    })
}

// ============================================================
// Chapter Splitting Helpers
// ============================================================

/// All candidate patterns for auto-detection, ordered by specificity
fn chapter_candidate_patterns() -> Vec<(&'static str, regex::Regex)> {
    // CN number component shared across patterns
    // Matches: 零一二三四五六七八九十百千万亿 and Arabic digits, and combos like 一百二十三
    let cn_num = r"[零一二三四五六七八九十百千万亿壹贰叁肆伍陆柒捌玖拾佰仟\d]+";

    let patterns: Vec<(&str, String)> = vec![
        // ---- "第X章" family (most common) ----
        ("第X章", format!(r"(?m)^\s*第{cn_num}章[^\n]*")),
        // ---- "第X节" ----
        ("第X节", format!(r"(?m)^\s*第{cn_num}节[^\n]*")),
        // ---- "第X回" (classical novels) ----
        ("第X回", format!(r"(?m)^\s*第{cn_num}回[^\n]*")),
        // ---- "第X篇" ----
        ("第X篇", format!(r"(?m)^\s*第{cn_num}篇[^\n]*")),
        // ---- "第X卷" (volume-level, less common as chapter) ----
        ("第X卷", format!(r"(?m)^\s*第{cn_num}卷[^\n]*")),
        // ---- "第X部" ----
        ("第X部", format!(r"(?m)^\s*第{cn_num}部[^\n]*")),
        // ---- "第X集" ----
        ("第X集", format!(r"(?m)^\s*第{cn_num}集[^\n]*")),
        // ---- "第X幕" (screenplay/drama style) ----
        ("第X幕", format!(r"(?m)^\s*第{cn_num}幕[^\n]*")),
        // ---- "第X番" ----
        ("第X番", format!(r"(?m)^\s*第{cn_num}番[^\n]*")),
        // ---- "第X话" ----
        ("第X话", format!(r"(?m)^\s*第{cn_num}[话話][^\n]*")),
        // ---- "Chapter N" (English) ----
        ("Chapter N", r"(?mi)^\s*chapter\s+\d+[^\n]*".to_string()),
        // ---- Bare numeric: "001.", "1.", "001 ", standalone number lines ----
        ("数字章节", r"(?m)^\s*\d{1,4}[.、]\s*\S[^\n]*".to_string()),
        // ---- "卷X 章X" combo ----
        (
            "卷X章X",
            format!(r"(?m)^\s*卷{cn_num}\s+第?{cn_num}章[^\n]*"),
        ),
        // ---- "正文 第X章" (some sites prepend 正文) ----
        ("正文第X章", format!(r"(?m)^\s*正文\s+第{cn_num}章[^\n]*")),
        // ---- "引子/楔子/序章/序/尾声/番外" as standalone section headers ----
        (
            "特殊章节",
            r"(?m)^\s*(引子|楔子|序章|序幕|序言|尾声|番外|终章|后记|前言|楔|序)[^\n]*".to_string(),
        ),
    ];

    patterns
        .into_iter()
        .filter_map(|(name, pat)| regex::Regex::new(&pat).ok().map(|re| (name, re)))
        .collect()
}

/// Split text using a regex. Captures the whole line containing the match as title.
fn split_by_regex(text: &str, re: &regex::Regex) -> Vec<(String, String)> {
    // Find all match positions; for each match, expand to the full line for the title
    let matches: Vec<(usize, String)> = re
        .find_iter(text)
        .map(|m| {
            let title = m.as_str().trim().to_string();
            // Use the start of the line (start of match after trimming is fine)
            (m.start(), title)
        })
        .collect();

    if matches.is_empty() {
        return vec![("全文".into(), text.to_string())];
    }

    let mut chapters = Vec::new();
    for (i, (start, title)) in matches.iter().enumerate() {
        let end = if i + 1 < matches.len() {
            matches[i + 1].0
        } else {
            text.len()
        };
        let content = text[*start..end].to_string();
        // Skip very short "chapters" (< 50 chars of actual content) — likely false positives
        // But keep them if it's the only match
        if matches.len() == 1 || content.trim().len() > 50 {
            chapters.push((title.clone(), content));
        }
    }

    if chapters.is_empty() {
        vec![("全文".into(), text.to_string())]
    } else {
        chapters
    }
}

fn auto_split_chapters_with_method(text: &str) -> (Vec<(String, String)>, String) {
    let candidates = chapter_candidate_patterns();
    let text_len = text.len();

    // We need a minimum number of matches and reasonable avg chapter size
    let mut best: Option<(usize, Vec<(String, String)>, &str)> = None; // (score, chapters, pattern_name)

    for (name, re) in &candidates {
        // Skip "特殊章节" in the primary pass — we'll merge those later
        if *name == "特殊章节" {
            continue;
        }

        let match_count = re.find_iter(text).count();
        if match_count == 0 {
            continue;
        }

        let chapters = split_by_regex(text, re);
        let ch_count = chapters.len();

        if ch_count < 2 {
            continue; // Need at least 2 chapters to be a valid split
        }

        // Calculate avg chapter size
        let avg_size = text_len / ch_count;

        // Score: prefer patterns that give reasonable chapter sizes (1000-20000 chars)
        // and a decent number of chapters
        let size_score = if avg_size >= 500 && avg_size <= 30000 {
            100
        } else if avg_size >= 200 && avg_size <= 50000 {
            50
        } else {
            10
        };

        let count_score = ch_count.min(500); // More chapters = more confidence (capped)

        let total_score = size_score * count_score;

        if best.as_ref().map_or(true, |(s, _, _)| total_score > *s) {
            best = Some((total_score, chapters, name));
        }
    }

    match best {
        Some((_, chapters, name)) => (chapters, name.to_string()),
        None => {
            // Last resort: try splitting by blank-line separated blocks if they look like chapters
            // Or just return the whole text
            (vec![("全文".into(), text.to_string())], "全文".into())
        }
    }
}

// ============================================================
// Phase 2: Novel Import
// ============================================================

fn decode_novel_text_bytes(bytes: &[u8]) -> String {
    match String::from_utf8(bytes.to_vec()) {
        Ok(s) => s,
        Err(_) => {
            // 移动端/旧书源常见 GBK/GB2312/GB18030 文本，统一按 GBK 兼容解码兜底。
            let (decoded, _, _) = encoding_rs::GBK.decode(bytes);
            decoded.into_owned()
        }
    }
}

fn build_novel_preview_value(
    raw: &str,
    source_file: &str,
    chapter_pattern: Option<String>,
) -> Result<serde_json::Value, String> {
    let total_chars = raw.chars().count();
    let total_bytes = raw.len();

    // Show first 2000 chars
    let preview: String = raw.chars().take(2000).collect();

    // Check line endings
    let has_crlf = raw.contains("\r\n");
    let has_cr_only = !has_crlf && raw.contains('\r');
    let has_lf = raw.contains('\n');
    let line_ending = if has_crlf {
        "CRLF (\\r\\n)"
    } else if has_cr_only {
        "CR only (\\r)"
    } else if has_lf {
        "LF (\\n)"
    } else {
        "No line breaks found!"
    };

    let line_count = raw.lines().count();

    // Test all candidate patterns
    let mut pattern_results = Vec::new();

    if let Some(ref custom) = chapter_pattern {
        if let Ok(re) = regex::Regex::new(custom) {
            let matches: Vec<String> = re
                .find_iter(raw)
                .take(5)
                .map(|m| m.as_str().trim().to_string())
                .collect();
            let count = re.find_iter(raw).count();
            pattern_results.push(serde_json::json!({
                "pattern": custom,
                "name": "自定义",
                "matches": count,
                "first_5": matches,
            }));
        }
    }

    for (name, re) in chapter_candidate_patterns() {
        let count = re.find_iter(raw).count();
        let first_5: Vec<String> = re
            .find_iter(raw)
            .take(5)
            .map(|m| m.as_str().trim().to_string())
            .collect();
        pattern_results.push(serde_json::json!({
            "pattern": re.as_str(),
            "name": name,
            "matches": count,
            "first_5": first_5,
        }));
    }

    // Auto-detect result
    let (auto_chapters, auto_method) = auto_split_chapters_with_method(raw);
    let preview_boundary_table = build_chapter_boundary_table(
        "preview",
        source_file,
        &auto_chapters,
        &auto_method,
        "detected",
    );

    Ok(serde_json::json!({
        "total_chars": total_chars,
        "total_bytes": total_bytes,
        "line_count": line_count,
        "line_ending": line_ending,
        "preview_first_2000": preview,
        "pattern_results": pattern_results,
        "auto_detected_chapters": auto_chapters.len(),
        "auto_first_5_titles": auto_chapters.iter().take(5).map(|(t, _)| t.clone()).collect::<Vec<_>>(),
        "auto_detection_method": auto_method,
        "boundary_table": preview_boundary_table,
    }))
}

fn import_novel_text_to_skill_impl(
    app: tauri::AppHandle,
    skill_id: String,
    source_file: String,
    raw: String,
    title: String,
    author: String,
    chapter_pattern: Option<String>,
) -> Result<ImportResult, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let novel_id = Uuid::new_v4().to_string();
    let novel_dir = skill_dir.join("novels").join(&novel_id);
    let chapters_dir = novel_dir.join("chapters");
    std::fs::create_dir_all(&chapters_dir).map_err(|e| format!("创建小说目录失败: {}", e))?;

    // Chapter splitting: use user pattern or auto-detect
    let (chapters, detection_method): (Vec<(String, String)>, String) =
        if let Some(ref custom) = chapter_pattern {
            // User-provided custom regex
            let re = regex::Regex::new(custom).map_err(|e| format!("章节正则无效: {}", e))?;
            (split_by_regex(&raw, &re), "custom_regex".into())
        } else {
            // Auto-detect: try multiple common patterns, pick the one that gives best results
            auto_split_chapters_with_method(&raw)
        };

    // Write each chapter
    for (i, (_, content)) in chapters.iter().enumerate() {
        let filename = format!("{:03}.txt", i + 1);
        std::fs::write(chapters_dir.join(&filename), content)
            .map_err(|e| format!("写入章节失败: {}", e))?;
    }

    let total = chapters.len();
    let first_title = chapters.first().map(|(t, _)| t.clone()).unwrap_or_default();
    let last_title = chapters.last().map(|(t, _)| t.clone()).unwrap_or_default();
    let boundary_table = build_chapter_boundary_table(
        &novel_id,
        &source_file,
        &chapters,
        &detection_method,
        "confirmed",
    );
    write_chapter_boundaries(&skill_dir, &novel_id, &boundary_table)?;

    // Save novel metadata
    let novel = SourceNovel {
        id: novel_id.clone(),
        title: title.clone(),
        author: author.clone(),
        total_chapters: total,
        imported_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    };
    let novel_meta_path = novel_dir.join("meta.yaml");
    let novel_yaml =
        serde_yaml::to_string(&novel).map_err(|e| format!("序列化小说元数据失败: {}", e))?;
    std::fs::write(&novel_meta_path, novel_yaml)
        .map_err(|e| format!("写入小说元数据失败: {}", e))?;

    // Update skill meta
    let mut meta = read_skill_meta(&skill_dir)?;
    meta.source_novels.push(novel);
    meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    write_skill_meta(&skill_dir, &meta)?;

    Ok(ImportResult {
        success: true,
        novel_id,
        total_chapters: total,
        first_chapter_title: first_title,
        last_chapter_title: last_title,
        boundary_table,
        error: None,
    })
}

/// 诊断命令：预览文件内容和章节匹配情况
#[tauri::command]
pub async fn preview_novel_chapters(
    file_path: String,
    chapter_pattern: Option<String>,
) -> Result<serde_json::Value, String> {
    // Read with encoding detection
    let bytes = std::fs::read(&file_path).map_err(|e| format!("读取文件失败: {}", e))?;
    let raw = decode_novel_text_bytes(&bytes);
    build_novel_preview_value(&raw, &file_path, chapter_pattern)
}

/// 移动端诊断命令：从前端读取到的文本内容预览章节，避免 Android content:// URI 被当成本地路径。
#[tauri::command]
pub async fn preview_novel_text_chapters(
    source_file: String,
    content: String,
    chapter_pattern: Option<String>,
) -> Result<serde_json::Value, String> {
    build_novel_preview_value(&content, &source_file, chapter_pattern)
}

#[tauri::command]
pub async fn import_novel_to_skill(
    app: tauri::AppHandle,
    skill_id: String,
    file_path: String,
    title: String,
    author: String,
    chapter_pattern: Option<String>,
) -> Result<ImportResult, String> {
    // Read the whole txt file, with encoding detection for GBK/GB2312/etc.
    let bytes = std::fs::read(&file_path).map_err(|e| format!("读取文件失败: {}", e))?;
    let raw = decode_novel_text_bytes(&bytes);
    import_novel_text_to_skill_impl(
        app,
        skill_id,
        file_path,
        raw,
        title,
        author,
        chapter_pattern,
    )
}

#[tauri::command]
pub async fn import_novel_text_to_skill(
    app: tauri::AppHandle,
    skill_id: String,
    source_file: String,
    content: String,
    title: String,
    author: String,
    chapter_pattern: Option<String>,
) -> Result<ImportResult, String> {
    import_novel_text_to_skill_impl(
        app,
        skill_id,
        source_file,
        content,
        title,
        author,
        chapter_pattern,
    )
}

// ============================================================
// Model Context Query (models.dev)
// ============================================================

/// Cached models.dev data (provider -> model -> context)
static MODELS_DEV_CACHE: std::sync::OnceLock<
    tokio::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>>,
> = std::sync::OnceLock::new();

fn models_dev_mutex() -> &'static tokio::sync::Mutex<Option<(std::time::Instant, serde_json::Value)>>
{
    MODELS_DEV_CACHE.get_or_init(|| tokio::sync::Mutex::new(None))
}

/// Query model context window from models.dev API.
/// Returns { context: number, output: number, model_name: string, provider: string } or error.
#[tauri::command]
pub async fn query_model_context(
    model: String,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
) -> Result<serde_json::Value, String> {
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    // Fetch with 15-min cache
    let data = {
        let mut guard = models_dev_mutex().lock().await;
        let now = std::time::Instant::now();
        if let Some((ts, ref cached)) = *guard {
            if now.duration_since(ts).as_secs() < 900 {
                cached.clone()
            } else {
                let fetched = fetch_models_dev(&proxy_config).await?;
                *guard = Some((now, fetched.clone()));
                fetched
            }
        } else {
            let fetched = fetch_models_dev(&proxy_config).await?;
            *guard = Some((now, fetched.clone()));
            fetched
        }
    };

    // Search: the model id might be "gpt-4o", "claude-sonnet-4-20250514", "deepseek-chat", etc.
    // models.dev structure: { provider: { models: { model_id: { limit: { context, output } } } } }
    let obj = data.as_object().ok_or("models.dev 数据格式异常")?;

    // First try exact match across all providers
    for (provider_id, provider_val) in obj {
        if let Some(models) = provider_val.get("models").and_then(|m| m.as_object()) {
            if let Some(model_data) = models.get(&model) {
                return Ok(build_model_info(provider_id, &model, model_data));
            }
        }
    }

    // Fuzzy match: model string might be a substring of the full id, or vice versa
    let model_lower = model.to_lowercase();
    for (provider_id, provider_val) in obj {
        if let Some(models) = provider_val.get("models").and_then(|m| m.as_object()) {
            for (mid, mdata) in models {
                let mid_lower = mid.to_lowercase();
                // Match: "gpt-4o" in "openai/gpt-4o", or "claude-sonnet-4-20250514" contains "claude-sonnet-4"
                if mid_lower.contains(&model_lower)
                    || model_lower.contains(&mid_lower)
                    || mid_lower
                        .split('/')
                        .last()
                        .map_or(false, |s| s == model_lower)
                    || mid_lower
                        .split('/')
                        .last()
                        .map_or(false, |s| model_lower.contains(s))
                {
                    return Ok(build_model_info(provider_id, mid, mdata));
                }
            }
        }
    }

    Err(format!("未在 models.dev 中找到模型: {}", model))
}

fn build_model_info(provider: &str, model_id: &str, data: &serde_json::Value) -> serde_json::Value {
    let context = data
        .pointer("/limit/context")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output = data
        .pointer("/limit/output")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let name = data
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or(model_id);
    serde_json::json!({
        "context": context,
        "output": output,
        "model_name": name,
        "model_id": model_id,
        "provider": provider,
    })
}

async fn fetch_models_dev(proxy_config: &LlmProxyConfig) -> Result<serde_json::Value, String> {
    let client = build_http_client(Some(std::time::Duration::from_secs(15)), proxy_config)?;
    let resp = client
        .get("https://models.dev/api.json")
        .send()
        .await
        .map_err(|e| format!("请求 models.dev 失败: {}", e))?;
    if !resp.status().is_success() {
        return Err(format!("models.dev 返回 {}", resp.status()));
    }
    resp.json::<serde_json::Value>()
        .await
        .map_err(|e| format!("解析 models.dev 响应失败: {}", e))
}

/// Conservative token estimator for Skill reading batches.
fn estimate_skill_text_tokens(text: &str) -> usize {
    // 中文网文、标点和换行混合时，chars*1.6 比常见 tokenizer 更保守。
    ((text.chars().count() as f64) * 1.6).ceil() as usize
}

fn normalize_skill_context_tokens(
    context_length: Option<usize>,
    long_context_enabled: bool,
) -> usize {
    let detected = context_length.unwrap_or(SKILL_DEFAULT_CONTEXT_TOKENS);
    if long_context_enabled {
        detected.max(SKILL_LONG_CONTEXT_HINT_TOKENS)
    } else {
        detected.max(SKILL_MIN_INPUT_BUDGET_TOKENS * 4)
    }
}

fn skill_prompt_reserved_tokens(dimension_count: usize) -> usize {
    SKILL_PROMPT_BASE_RESERVED_TOKENS + dimension_count * SKILL_PROMPT_PER_DIMENSION_TOKENS
}

fn skill_safety_margin_tokens(context_tokens: usize) -> usize {
    (((context_tokens as f64) * SKILL_SAFETY_MARGIN_RATIO).ceil() as usize)
        .max(SKILL_MIN_SAFETY_MARGIN_TOKENS)
}

fn calc_skill_input_budget_tokens(
    context_length: Option<usize>,
    long_context_enabled: bool,
    max_tokens: u32,
    dimension_count: usize,
) -> (usize, usize, usize, usize, usize) {
    let context_tokens = normalize_skill_context_tokens(context_length, long_context_enabled);
    let mut prompt_reserved = skill_prompt_reserved_tokens(dimension_count);
    let mut safety_margin = skill_safety_margin_tokens(context_tokens);

    // 小窗口模型无法同时容纳完整提示、长输出和大输入，预算层先降级保守估算。
    if prompt_reserved
        .saturating_add(safety_margin)
        .saturating_add(SKILL_MIN_INPUT_BUDGET_TOKENS)
        >= context_tokens
    {
        safety_margin = (context_tokens / 10).max(4_000);
        prompt_reserved = context_tokens
            .saturating_sub(safety_margin)
            .saturating_sub(SKILL_MIN_INPUT_BUDGET_TOKENS)
            .saturating_sub(4_000)
            .max(4_000);
    }

    let max_safe_output = context_tokens
        .saturating_sub(prompt_reserved)
        .saturating_sub(safety_margin)
        .saturating_sub(SKILL_MIN_INPUT_BUDGET_TOKENS)
        .max(1);
    let output_tokens = (max_tokens as usize).max(1).min(max_safe_output);
    let reserved = output_tokens
        .saturating_add(prompt_reserved)
        .saturating_add(safety_margin);
    let available_input = context_tokens
        .saturating_sub(reserved)
        .max(SKILL_MIN_INPUT_BUDGET_TOKENS);
    (
        context_tokens,
        output_tokens,
        prompt_reserved,
        safety_margin.min(context_tokens),
        available_input,
    )
}

fn chapter_batch_fingerprint(batch_index: usize, chapters: &[(ChapterBoundary, String)]) -> String {
    let mut source = format!("batch:{}|count:{}", batch_index, chapters.len());
    for (boundary, text) in chapters {
        source.push_str(&format!(
            "|{}:{}:{}:{}",
            boundary.chapter_index,
            boundary.chapter_id,
            boundary.content_hash,
            stable_content_hash(text)
        ));
    }
    stable_content_hash(&source)
}

fn batch_chapter_hashes(chapters: &[(ChapterBoundary, String)]) -> Vec<String> {
    chapters
        .iter()
        .map(|(boundary, text)| {
            if boundary.content_hash.trim().is_empty() {
                stable_content_hash(text)
            } else {
                boundary.content_hash.clone()
            }
        })
        .collect()
}

fn truncate_to_estimated_tokens(text: &str, max_tokens: usize) -> (String, bool) {
    let max_chars = ((max_tokens as f64) / 1.6).floor() as usize;
    if max_chars == 0 || text.chars().count() <= max_chars {
        return (text.to_string(), false);
    }
    let mut truncated = text.chars().take(max_chars).collect::<String>();
    truncated.push_str("\n\n[系统提示：本章因单章长度超过安全预算，已按上下文预算截断。]");
    (truncated, true)
}

fn build_skill_analysis_budget_plan(
    novel_id: &str,
    analysis_mode: &str,
    chapter_texts: &[(ChapterBoundary, String)],
    context_length: Option<usize>,
    long_context_enabled: bool,
    max_tokens: u32,
    dimension_count: usize,
    max_chapters_per_batch: usize,
) -> (SkillAnalysisBudgetPlan, Vec<WorkItem>) {
    let (context_tokens, output_tokens, prompt_reserved, safety_margin, available_input) =
        calc_skill_input_budget_tokens(
            context_length,
            long_context_enabled,
            max_tokens,
            dimension_count,
        );
    let chapter_limit = max_chapters_per_batch.max(1);
    let packing_input_budget = ((available_input as f64) * 0.90).floor() as usize;
    let packing_input_budget = packing_input_budget.max(SKILL_MIN_INPUT_BUDGET_TOKENS);
    let mut batches: Vec<Vec<(ChapterBoundary, String)>> = Vec::new();
    let mut current_batch: Vec<(ChapterBoundary, String)> = Vec::new();
    let mut current_tokens: usize = 0;

    for (boundary, text) in chapter_texts {
        let chapter_tokens = estimate_skill_text_tokens(text);
        let would_exceed_budget =
            !current_batch.is_empty() && current_tokens + chapter_tokens > packing_input_budget;
        let would_exceed_count = !current_batch.is_empty() && current_batch.len() >= chapter_limit;
        if would_exceed_budget || would_exceed_count {
            batches.push(std::mem::take(&mut current_batch));
            current_tokens = 0;
        }

        current_tokens = current_tokens.saturating_add(chapter_tokens);
        current_batch.push((boundary.clone(), text.clone()));
    }

    if !current_batch.is_empty() {
        batches.push(current_batch);
    }

    let mut work_items = Vec::new();
    let mut batch_plans = Vec::new();
    let mut estimated_total_text_tokens = 0usize;
    for (batch_index, batch) in batches.into_iter().enumerate() {
        let estimated_text_tokens = batch
            .iter()
            .map(|(_, text)| estimate_skill_text_tokens(text))
            .sum::<usize>();
        estimated_total_text_tokens =
            estimated_total_text_tokens.saturating_add(estimated_text_tokens);
        let estimated_total_request_tokens = estimated_text_tokens
            .saturating_add(prompt_reserved)
            .saturating_add(output_tokens);
        let start_chapter = batch
            .first()
            .map(|(boundary, _)| boundary.chapter_index)
            .unwrap_or(0);
        let end_chapter = batch
            .last()
            .map(|(boundary, _)| boundary.chapter_index)
            .unwrap_or(0);
        let fingerprint = chapter_batch_fingerprint(batch_index, &batch);
        batch_plans.push(SkillAnalysisBatchPlan {
            batch_index,
            start_chapter,
            end_chapter,
            chapter_count: batch.len(),
            estimated_text_tokens,
            estimated_total_request_tokens,
            fingerprint: fingerprint.clone(),
        });
        work_items.push(WorkItem {
            batch_index,
            chapter_texts: batch,
            fingerprint,
            estimated_text_tokens,
            estimated_total_request_tokens,
            input_budget_tokens: packing_input_budget,
        });
    }

    (
        SkillAnalysisBudgetPlan {
            schema_version: 1,
            novel_id: novel_id.to_string(),
            analysis_mode: analysis_mode.to_string(),
            long_context_enabled,
            context_tokens,
            output_tokens,
            prompt_reserved_tokens: prompt_reserved,
            safety_margin_tokens: safety_margin,
            available_input_tokens: available_input,
            max_chapters_per_batch: chapter_limit,
            estimated_total_text_tokens,
            batches: batch_plans,
            created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        },
        work_items,
    )
}

fn work_item_signature(item: &WorkItem) -> WorkItemSignature {
    WorkItemSignature {
        batch_index: item.batch_index,
        fingerprint: item.fingerprint.clone(),
        chapter_hashes: batch_chapter_hashes(&item.chapter_texts),
    }
}

fn cached_batch_matches_signature(
    result: &BatchAnalysisResult,
    signature: &WorkItemSignature,
) -> bool {
    if result.batch_fingerprint.trim().is_empty() {
        return false;
    }
    result.batch_index == signature.batch_index
        && result.batch_fingerprint == signature.fingerprint
        && result.chapter_hashes == signature.chapter_hashes
}

// ============================================================
// Phase 3: Analysis Pipeline
// ============================================================

#[tauri::command]
pub async fn start_skill_analysis(
    app: tauri::AppHandle,
    skill_id: String,
    novel_id: String,
    batch_size: Option<usize>,
    max_workers: Option<usize>,
    dimensions: Option<Vec<String>>,
    analysis_mode: Option<String>,
    endpoint: String,
    api_key: String,
    model: String,
    context_length: Option<usize>, // model context window in tokens (from models.dev)
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    max_tokens: Option<u32>,
    long_context_enabled: Option<bool>,
) -> Result<GenericResult, String> {
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    let requested_output_max_tokens = max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS);
    let long_context_enabled = long_context_enabled.unwrap_or(false);
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let mut meta = read_skill_meta(&skill_dir)?;

    let active_analysis_mode = normalize_analysis_mode(
        analysis_mode
            .as_deref()
            .or(Some(meta.analysis_config.analysis_mode.as_str())),
    );
    let (batch_sz, workers) = if active_analysis_mode == ANALYSIS_MODE_FAST_PARALLEL {
        (
            batch_size
                .unwrap_or(meta.analysis_config.batch_size.max(1))
                .max(1),
            max_workers
                .unwrap_or(meta.analysis_config.max_parallel_workers.max(1))
                .clamp(1, 5),
        )
    } else {
        // 连贯读文保持单 worker 串行，但每个 batch 的章节数由上下文预算自动装箱。
        (
            batch_size
                .unwrap_or(SKILL_AUTO_MAX_CHAPTERS_PER_BATCH)
                .max(1),
            1,
        )
    };

    // Get selected dimensions
    let selected_dims: Vec<AnalysisDimension> = if let Some(dim_ids) = dimensions {
        meta.analysis_config
            .analysis_dimensions
            .iter()
            .filter(|d| dim_ids.contains(&d.id))
            .cloned()
            .collect()
    } else {
        meta.analysis_config.analysis_dimensions.clone()
    };

    if selected_dims.is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未选择分析维度".into()),
        });
    }

    // Read chapter files
    let chapters_dir = skill_dir.join("novels").join(&novel_id).join("chapters");
    let mut chapter_files: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&chapters_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().map_or(false, |e| e == "txt") {
                chapter_files.push(p);
            }
        }
    }
    chapter_files.sort();

    if chapter_files.is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到章节文件".into()),
        });
    }

    // Read all chapter texts with Stage 0 boundary metadata.
    let boundary_table = read_chapter_boundaries(&skill_dir, &novel_id).unwrap_or_else(|| {
        let fallback_chapters: Vec<(String, String)> = chapter_files
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let title = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("chapter")
                    .to_string();
                let text = std::fs::read_to_string(path).unwrap_or_default();
                (format!("第{}章 {}", i + 1, title), text)
            })
            .collect();
        build_chapter_boundary_table(
            &novel_id,
            "",
            &fallback_chapters,
            "existing_chapter_files",
            "detected",
        )
    });
    let boundary_by_filename: HashMap<String, ChapterBoundary> = boundary_table
        .chapters
        .iter()
        .cloned()
        .map(|b| (b.filename.clone(), b))
        .collect();
    let mut chapter_texts: Vec<(ChapterBoundary, String)> = Vec::new();
    for (i, path) in chapter_files.iter().enumerate() {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let boundary = boundary_by_filename
            .get(&filename)
            .cloned()
            .unwrap_or_else(|| {
                let chapter_index = i + 1;
                ChapterBoundary {
                    chapter_id: make_chapter_id(chapter_index, &filename, &text),
                    filename,
                    chapter_index,
                    title: path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("chapter")
                        .to_string(),
                    char_count: text.chars().count(),
                    start_offset: 0,
                    end_offset: text.chars().count(),
                    confidence: 0.55,
                    content_hash: stable_content_hash(&text),
                }
            });
        chapter_texts.push((boundary, text));
    }

    let (budget_plan, planned_work_items) = build_skill_analysis_budget_plan(
        &novel_id,
        &active_analysis_mode,
        &chapter_texts,
        context_length,
        long_context_enabled,
        requested_output_max_tokens,
        selected_dims.len(),
        batch_sz,
    );
    let output_max_tokens = budget_plan.output_tokens as u32;
    let _ = write_yaml_file(
        &budget_plan_path(&skill_dir, &novel_id),
        &budget_plan,
        "读文预算计划",
    );

    let dim_ids: Vec<String> = selected_dims.iter().map(|d| d.id.clone()).collect();

    // ---- Checkpoint/Resume: load existing analysis results from disk ----
    let analysis_dir = skill_dir.join("novels").join(&novel_id).join("analysis");
    let _ = std::fs::create_dir_all(&analysis_dir);
    let mut cached_results: Vec<BatchAnalysisResult> = Vec::new();
    let mut cached_batch_dims: HashMap<usize, Vec<String>> = HashMap::new(); // batch_index -> completed dim_ids
    let current_work_by_index: HashMap<usize, WorkItemSignature> = planned_work_items
        .iter()
        .map(|item| (item.batch_index, work_item_signature(item)))
        .collect();

    if let Ok(entries) = std::fs::read_dir(&analysis_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map_or(false, |e| e == "yaml" || e == "yml")
            {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(result) = serde_yaml::from_str::<BatchAnalysisResult>(&content) {
                        // Only count results for dimensions we're analyzing
                        let matches_current_batch = current_work_by_index
                            .get(&result.batch_index)
                            .map(|signature| cached_batch_matches_signature(&result, signature))
                            .unwrap_or(false);
                        if dim_ids.contains(&result.dimension) && matches_current_batch {
                            cached_batch_dims
                                .entry(result.batch_index)
                                .or_default()
                                .push(result.dimension.clone());
                            cached_results.push(result);
                        }
                    }
                }
            }
        }
    }

    // A batch is "complete" if it has results for ALL selected dimensions
    let completed_batches: HashSet<usize> = cached_batch_dims
        .iter()
        .filter(|(_, dims)| dim_ids.iter().all(|d| dims.contains(d)))
        .map(|(batch_idx, _)| *batch_idx)
        .collect();

    let resumed_count = completed_batches.len();
    let resumed_techniques: usize = cached_results
        .iter()
        .filter(|r| completed_batches.contains(&r.batch_index))
        .map(|r| r.patterns.len())
        .sum();

    // Build work queue: skip batches that have cached results for all dimensions
    let mut work_items: VecDeque<WorkItem> = VecDeque::new();
    for item in planned_work_items {
        if !completed_batches.contains(&item.batch_index) {
            work_items.push_back(item);
        }
    }

    let total_tasks = budget_plan.batches.len(); // total = all batches (including cached)
    let cancelled = Arc::new(AtomicBool::new(false));

    let initial_workers: Vec<WorkerStatus> = (0..workers)
        .map(|i| WorkerStatus {
            id: i,
            dimension: String::new(),
            batch_range: String::new(),
            status: "idle".into(),
            generated_chars: 0,
            retry_count: 0,
            error_message: String::new(),
        })
        .collect();

    let resume_detail = if resumed_count > 0 {
        format!(
            "已从缓存恢复 {}/{} 个批次（{}个技巧），继续分析剩余批次...",
            resumed_count, total_tasks, resumed_techniques
        )
    } else {
        String::new()
    };

    let state = Arc::new(Mutex::new(AnalysisState {
        progress: AnalysisProgress {
            analysis_mode: active_analysis_mode.clone(),
            stage_statuses: build_stage_statuses(&active_analysis_mode, &skill_dir, &novel_id),
            total_tasks,
            completed_tasks: resumed_count, // start from cached count
            failed_tasks: 0,
            current_workers: initial_workers,
            discovered_techniques: resumed_techniques,
            latest_technique: String::new(),
            phase: "analyzing".into(),
            phase_detail: resume_detail,
        },
        cancelled: cancelled.clone(),
    }));

    // Store state for progress queries and cancellation
    {
        let mut states = get_analysis_states().lock().await;
        states.insert(skill_id.clone(), state.clone());
    }

    // Update skill status
    meta.status = "analyzing".into();
    meta.analysis_config.schema_version = default_analysis_schema_version();
    meta.analysis_config.analysis_mode = active_analysis_mode.clone();
    meta.analysis_config.batch_size = batch_sz;
    meta.analysis_config.max_parallel_workers = workers;
    meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    write_skill_meta(&skill_dir, &meta)?;

    // Launch analysis in background
    let app_clone = app.clone();
    let skill_id_clone = skill_id.clone();
    let novel_id_clone = novel_id.clone();
    let skill_dir_clone = skill_dir.clone();
    let work_queue = Arc::new(Mutex::new(work_items));
    // Pre-populate results with cached analysis (only from completed batches)
    let cached_for_results: Vec<BatchAnalysisResult> = cached_results
        .into_iter()
        .filter(|r| completed_batches.contains(&r.batch_index))
        .collect();
    let results: Arc<Mutex<Vec<BatchAnalysisResult>>> = Arc::new(Mutex::new(cached_for_results));
    let proxy_config_clone = proxy_config.clone();
    let active_analysis_mode_clone = active_analysis_mode.clone();
    let boundary_table_clone = boundary_table.clone();
    let chapter_texts_for_stages = chapter_texts.clone();

    tokio::spawn(async move {
        let all_cached = work_queue.lock().await.is_empty();

        // Emit initial progress (shows resume info if applicable)
        {
            let s = state.lock().await;
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        let api_url = normalize_chat_url(&endpoint);
        // Use streaming client (no global timeout — streaming can take a long time)
        let client = match super::llm_shared::build_streaming_client(&proxy_config_clone) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[skill_analysis] Failed to build client: {}", e);
                return;
            }
        };

        let thin_read_for_analysis = if active_analysis_mode_clone == ANALYSIS_MODE_COHERENT_SERIAL
        {
            {
                let mut s = state.lock().await;
                set_stage_status(
                    &mut s.progress,
                    "stage_1_thin_read",
                    "running",
                    "正在基于章节边界表生成全书薄读...",
                );
                s.progress.phase_detail = "Stage 1：正在生成全书薄读...".into();
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );
            }
            let summary = load_or_generate_thin_read(
                &client,
                &api_url,
                &api_key,
                &model,
                output_max_tokens,
                &skill_dir_clone,
                &novel_id_clone,
                &boundary_table_clone,
                &chapter_texts_for_stages,
            )
            .await;
            {
                let mut s = state.lock().await;
                set_stage_status(
                    &mut s.progress,
                    "stage_1_thin_read",
                    "done",
                    "全书薄读已写入阶段缓存",
                );
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );
            }
            Some(summary)
        } else {
            None
        };
        let rolling_memory: Arc<Mutex<Option<RollingMemory>>> = Arc::new(Mutex::new(
            if active_analysis_mode_clone == ANALYSIS_MODE_COHERENT_SERIAL {
                Some(load_rolling_memory(&skill_dir_clone, &novel_id_clone))
            } else {
                None
            },
        ));

        if !all_cached {
            if active_analysis_mode_clone == ANALYSIS_MODE_COHERENT_SERIAL {
                let mut s = state.lock().await;
                set_stage_status(
                    &mut s.progress,
                    "stage_2_rolling",
                    "running",
                    "正在逐章滚动更新记忆...",
                );
                s.progress.phase_detail = "Stage 2：正在顺序滚动读章...".into();
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );
            }
            // Spawn workers — each worker picks batches from the queue and analyzes ALL dimensions at once
            let mut handles = Vec::new();
            for worker_id in 0..workers {
                let queue = work_queue.clone();
                let state = state.clone();
                let results = results.clone();
                let cancelled = cancelled.clone();
                let client = client.clone();
                let api_url = api_url.clone();
                let api_key = api_key.clone();
                let model = model.clone();
                let app = app_clone.clone();
                let skill_dir = skill_dir_clone.clone();
                let novel_id = novel_id_clone.clone();
                let dim_ids = dim_ids.clone();
                let output_max_tokens = output_max_tokens;
                let active_analysis_mode = active_analysis_mode_clone.clone();
                let thin_read = thin_read_for_analysis.clone();
                let rolling_memory = rolling_memory.clone();
                let selected_dims = selected_dims.clone();

                handles.push(tokio::spawn(async move {
                loop {
                    if cancelled.load(Ordering::Relaxed) {
                        break;
                    }

                    // Get next work item (a batch of chapters)
                    let item = {
                        let mut q = queue.lock().await;
                        q.pop_front()
                    };

                    let item = match item {
                        Some(i) => i,
                        None => break, // Queue empty
                    };

                    let start_ch = item
                        .chapter_texts
                        .first()
                        .map(|(b, _)| b.chapter_index)
                        .unwrap_or(0);
                    let end_ch = item
                        .chapter_texts
                        .last()
                        .map(|(b, _)| b.chapter_index)
                        .unwrap_or(0);
                    let ch_count = item.chapter_texts.len();
                    let read_timeout_secs = if item.estimated_total_request_tokens > 500_000 {
                        420
                    } else if item.estimated_total_request_tokens > 250_000 {
                        300
                    } else if item.estimated_text_tokens > 100_000 {
                        180
                    } else {
                        120
                    };

                    // Update worker status
                    {
                        let mut s = state.lock().await;
                        if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                            w.dimension = "全维度分析".into();
                            w.batch_range = format!("Ch {}-{} ({}章)", start_ch, end_ch, ch_count);
                            w.status = "analyzing".into();
                            w.generated_chars = 0;
                            w.retry_count = 0;
                            w.error_message.clear();
                        }
                        let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                    }

                    // Build chapter text
                    let mut chapters_text = String::new();
                    let mut remaining_input_tokens = item.input_budget_tokens;
                    let mut request_truncated = false;
                    for (boundary, text) in &item.chapter_texts {
                        let chapter_tokens = estimate_skill_text_tokens(text);
                        let (text_for_request, truncated) =
                            truncate_to_estimated_tokens(text, remaining_input_tokens);
                        request_truncated = request_truncated || truncated;
                        remaining_input_tokens = remaining_input_tokens.saturating_sub(
                            chapter_tokens.min(remaining_input_tokens),
                        );
                        chapters_text.push_str(&format!(
                            "\n\n--- 第{}章 | {} | file={} | chapter_id={} | hash={} ---\n{}",
                            boundary.chapter_index,
                            boundary.title,
                            boundary.filename,
                            boundary.chapter_id,
                            boundary.content_hash,
                            text_for_request
                        ));
                    }
                    let truncation_note = if request_truncated {
                        "注意：本批至少一章因单章过长被预算层安全截断，请只基于可见原文学习写法，不要补全不可见内容。"
                    } else {
                        ""
                    };

                    let rolling_context = if active_analysis_mode == ANALYSIS_MODE_COHERENT_SERIAL
                    {
                        rolling_memory
                            .lock()
                            .await
                            .as_ref()
                            .map(rolling_memory_to_prompt)
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    let unified_prompt = build_analysis_prompt_for_mode(
                        &selected_dims,
                        &active_analysis_mode,
                        thin_read.as_ref(),
                        &rolling_context,
                    );

                    // Streaming LLM call for ALL dimensions
                    let body = build_chat_completion_body(
                        model.clone(),
                        serde_json::json!([
                            {"role": "system", "content": unified_prompt},
                            {"role": "user", "content": format!("请分析以下章节内容（第{}章 到 第{}章，共{}章），以json格式输出：\n{}\n{}", start_ch, end_ch, ch_count, truncation_note, chapters_text)}
                        ]),
                        0.3,
                        output_max_tokens,
                        true,
                        Some(serde_json::json!({"type": "json_object"})),
                    );

                    // Call LLM with retry + streaming
                    let mut accumulated_content = String::new();
                    let mut succeeded = false;
                    let max_retries = 3u32;

                    for attempt in 1..=max_retries {
                        accumulated_content.clear();

                        // Update retry status if not first attempt
                        if attempt > 1 {
                            let mut s = state.lock().await;
                            if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                w.status = "retrying".into();
                                w.retry_count = (attempt - 1) as usize;
                                w.generated_chars = 0;
                            }
                            let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                        }

                        let resp = client.post(&api_url)
                            .header("Authorization", format!("Bearer {}", api_key))
                            .header("Content-Type", "application/json")
                            .json(&body)
                            .send()
                            .await;

                        match resp {
                            Ok(r) if r.status().is_success() => {
                                // Reset error on successful connection
                                {
                                    let mut s = state.lock().await;
                                    if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                        w.status = "analyzing".into();
                                        w.error_message.clear();
                                    }
                                    let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                                }

                                // Stream SSE chunks
                                let mut stream = r.bytes_stream();
                                let mut buffer = String::new();
                                let mut decoder = StreamingUtf8Decoder::new();
                                let read_timeout = std::time::Duration::from_secs(read_timeout_secs);
                                let mut last_progress_emit = std::time::Instant::now();
                                let mut stream_error: Option<String> = None;

                                'stream_loop: loop {
                                    if cancelled.load(Ordering::Relaxed) { break; }

                                    let chunk_result = match tokio::time::timeout(read_timeout, stream.next()).await {
                                        Ok(Some(result)) => result,
                                        Ok(None) => break, // stream ended normally
                                        Err(_) => {
                                            // Timeout
                                            if accumulated_content.is_empty() {
                                                stream_error = Some(format!("流式响应超时({}s无数据)", read_timeout_secs));
                                            }
                                            break 'stream_loop;
                                        }
                                    };

                                    match chunk_result {
                                        Ok(chunk) => {
                                            let text = match decoder.push(&chunk) {
                                                Ok(text) => text,
                                                Err(e) => {
                                                    stream_error = Some(format!(
                                                        "stream UTF-8 decode failed: {}",
                                                        e
                                                    ));
                                                    break 'stream_loop;
                                                }
                                            };
                                            buffer.push_str(&text);

                                            while let Some(pos) = buffer.find('\n') {
                                                let line = buffer[..pos].trim().to_string();
                                                buffer = buffer[pos + 1..].to_string();

                                                if line.starts_with("data: ") {
                                                    let data = &line[6..];
                                                    if data == "[DONE]" { break 'stream_loop; }

                                                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(data) {
                                                        if let Some(c) = json.pointer("/choices/0/delta/content").and_then(|c| c.as_str()) {
                                                            accumulated_content.push_str(c);
                                                        }
                                                    }
                                                }
                                            }

                                            // Emit progress update every 500ms
                                            if last_progress_emit.elapsed().as_millis() > 500 {
                                                last_progress_emit = std::time::Instant::now();
                                                let mut s = state.lock().await;
                                                if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                                    w.generated_chars = accumulated_content.chars().count();
                                                }
                                                let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                                            }
                                        }
                                        Err(e) => {
                                            stream_error = Some(format!("流中断: {}", e));
                                            break;
                                        }
                                    }
                                }

                                if stream_error.is_none() {
                                    if let Err(e) = decoder.finish() {
                                        stream_error =
                                            Some(format!("stream UTF-8 decode failed: {}", e));
                                    }
                                }

                                if stream_error.is_none() && !accumulated_content.is_empty() {
                                    succeeded = true;
                                    break; // success — got data
                                }

                                // Stream failed with no data
                                let err_msg = stream_error.unwrap_or_else(|| "流式响应无数据".into());
                                eprintln!("[skill_analysis] Worker {} attempt {} stream failed: {}", worker_id, attempt, err_msg);
                                let mut s = state.lock().await;
                                if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                    w.error_message = err_msg;
                                }
                                let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                            }
                            Ok(r) => {
                                let status = r.status();
                                let err_text = r.text().await.unwrap_or_default();
                                let err_msg = format!("HTTP {} - {}", status, if err_text.len() > 200 { &err_text[..200] } else { &err_text });
                                eprintln!("[skill_analysis] Worker {} attempt {} failed: {}", worker_id, attempt, err_msg);
                                let mut s = state.lock().await;
                                if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                    w.error_message = err_msg;
                                }
                                let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                            }
                            Err(e) => {
                                let err_msg = format!("连接失败: {}", e);
                                eprintln!("[skill_analysis] Worker {} attempt {} error: {}", worker_id, attempt, err_msg);
                                let mut s = state.lock().await;
                                if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                    w.error_message = err_msg;
                                }
                                let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                            }
                        }

                        // Wait before retry (exponential backoff)
                        if attempt < max_retries {
                            let wait_secs = attempt as u64 * 5;
                            {
                                let mut s = state.lock().await;
                                if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                                    w.status = "retrying".into();
                                    w.error_message = format!("{}，{}秒后重试({}/{})", w.error_message, wait_secs, attempt, max_retries);
                                }
                                let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                            }
                            tokio::time::sleep(std::time::Duration::from_secs(wait_secs)).await;
                        }
                    }

                    // If all retries exhausted, mark as error and skip to next batch
                    if !succeeded {
                        eprintln!("[skill_analysis] Worker {} skipping batch Ch {}-{} after {} failed attempts", worker_id, start_ch, end_ch, max_retries);
                        let mut s = state.lock().await;
                        if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                            w.status = "error".into();
                            w.error_message = format!("Ch {}-{} 已跳过（{}次重试均失败）", start_ch, end_ch, max_retries);
                        }
                        s.progress.completed_tasks += 1;
                        s.progress.failed_tasks += 1;
                        let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                        continue; // skip to next work item
                    }

                    // Parse unified result — extract per-dimension patterns
                    let mut total_techniques = 0usize;
                    let mut latest_name = String::new();
                    let mut parsed_value: Option<serde_json::Value> = None;
                    let mut batch_results_for_memory: Vec<BatchAnalysisResult> = Vec::new();

                    if succeeded {
                        if let Some(parsed) = extract_json_value(&accumulated_content) {
                            let dims_obj = parsed.get("dimensions").and_then(|d| d.as_object());

                            for dim_id in &dim_ids {
                                let patterns = if let Some(dim_data) = dims_obj.and_then(|d| d.get(dim_id.as_str())) {
                                    parse_patterns_from_json(dim_data)
                                } else {
                                    Vec::new()
                                };

                                total_techniques += patterns.len();
                                if let Some(first) = patterns.first() {
                                    latest_name = first.name.clone();
                                }

                                let batch_result = BatchAnalysisResult {
                                    batch_index: item.batch_index,
                                    batch_fingerprint: item.fingerprint.clone(),
                                    start_chapter: start_ch,
                                    end_chapter: end_ch,
                                    chapter_hashes: batch_chapter_hashes(&item.chapter_texts),
                                    dimension: dim_id.clone(),
                                    patterns,
                                };

                                // Save raw analysis to disk
                                let analysis_dir = skill_dir.join("novels").join(&novel_id).join("analysis");
                                let _ = std::fs::create_dir_all(&analysis_dir);
                                let batch_file = analysis_dir.join(format!("{}_{:03}_{:03}.yaml", dim_id, start_ch, end_ch));
                                if let Ok(yaml) = serde_yaml::to_string(&batch_result) {
                                    let _ = std::fs::write(&batch_file, yaml);
                                }

                                batch_results_for_memory.push(batch_result.clone());
                                results.lock().await.push(batch_result);
                            }
                            parsed_value = Some(parsed);
                        }
                    }

                    if active_analysis_mode == ANALYSIS_MODE_COHERENT_SERIAL {
                        let (update, rolling_update_quality) = parsed_value
                            .as_ref()
                            .map(|value| {
                                parse_rolling_update(
                                    value,
                                    &item.chapter_texts,
                                    &batch_results_for_memory,
                                )
                            })
                            .unwrap_or_else(|| {
                                (
                                    fallback_rolling_update(
                                        &item.chapter_texts,
                                        &batch_results_for_memory,
                                    ),
                                    RollingUpdateQuality::DeterministicFallback,
                                )
                            });
                        let mut guard = rolling_memory.lock().await;
                        if let Some(memory) = guard.as_mut() {
                            update_rolling_memory(memory, update);
                            let _ = write_yaml_file(
                                &rolling_memory_path(&skill_dir, &novel_id),
                                memory,
                                "滚动记忆",
                            );
                        }
                        if rolling_update_quality == RollingUpdateQuality::DeterministicFallback {
                            let mut s = state.lock().await;
                            s.progress.phase_detail = format!(
                                "Stage 2：Ch {}-{} 的模型 rolling_update 缺失或不完整，已用正文锚点补齐滚动记忆",
                                start_ch, end_ch
                            );
                            let _ = app.emit(
                                "skill-analysis-progress",
                                serde_json::to_string(&s.progress).unwrap_or_default(),
                            );
                        }
                    }

                    // Update progress
                    {
                        let mut s = state.lock().await;
                        s.progress.completed_tasks += 1;
                        s.progress.discovered_techniques += total_techniques;
                        if !latest_name.is_empty() {
                            s.progress.latest_technique = latest_name;
                        }
                        if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                            w.status = "done".into();
                        }

                        let _ = app.emit("skill-analysis-progress", serde_json::to_string(&s.progress).unwrap_or_default());
                    }
                }

                // Mark worker idle
                {
                    let mut s = state.lock().await;
                    if let Some(w) = s.progress.current_workers.get_mut(worker_id) {
                        w.status = "idle".into();
                    }
                }
            }));
            }

            // Wait for all workers, detect panics
            for (i, h) in handles.into_iter().enumerate() {
                match h.await {
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("[skill_analysis] Worker {} panicked: {:?}", i, e);
                        let mut s = state.lock().await;
                        if let Some(w) = s.progress.current_workers.get_mut(i) {
                            w.status = "error".into();
                            w.error_message = format!("Worker异常退出: {}", e);
                        }
                        s.progress.failed_tasks += 1;
                        let _ = app_clone.emit(
                            "skill-analysis-progress",
                            serde_json::to_string(&s.progress).unwrap_or_default(),
                        );
                    }
                }
            }

            if active_analysis_mode_clone == ANALYSIS_MODE_COHERENT_SERIAL {
                let mut s = state.lock().await;
                set_stage_status(
                    &mut s.progress,
                    "stage_2_rolling",
                    "done",
                    "rolling memory 已写入阶段缓存",
                );
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );
            }

            // Check cancellation
            if cancelled.load(Ordering::Relaxed) {
                let mut s = state.lock().await;
                s.progress.phase = "cancelled".into();
                s.progress.phase_detail =
                    "用户取消了分析，已完成批次会保留为阶段缓存，下次可继续。".into();
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );

                if let Ok(mut meta) = read_skill_meta(&skill_dir_clone) {
                    meta.status = "draft".into();
                    meta.analysis_config.schema_version = default_analysis_schema_version();
                    meta.analysis_config.analysis_mode = active_analysis_mode_clone.clone();
                    meta.analysis_config.batch_size = batch_sz;
                    meta.analysis_config.max_parallel_workers = workers;
                    meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                    let _ = write_skill_meta(&skill_dir_clone, &meta);
                }
                return;
            }
        } // end if !all_cached
        if all_cached && active_analysis_mode_clone == ANALYSIS_MODE_COHERENT_SERIAL {
            let mut s = state.lock().await;
            set_stage_status(
                &mut s.progress,
                "stage_2_rolling",
                "done",
                "所有批次已从缓存恢复，沿用既有 rolling memory",
            );
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        // Synthesis phase
        {
            let mut s = state.lock().await;
            s.progress.phase = "synthesizing".into();
            s.progress.phase_detail = "正在合并分析结果...".into();
            set_stage_status(
                &mut s.progress,
                "stage_3_global",
                "running",
                "正在合并维度结果和阶段产物...",
            );
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        let all_results = results.lock().await.clone();

        // If no results at all, mark as error
        if all_results.is_empty() {
            let mut s = state.lock().await;
            s.progress.phase = "error".into();
            s.progress.phase_detail = "所有分析任务均失败，未获得任何结果".into();
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );

            if let Ok(mut meta) = read_skill_meta(&skill_dir_clone) {
                meta.status = "error".into();
                meta.analysis_config.schema_version = default_analysis_schema_version();
                meta.analysis_config.analysis_mode = active_analysis_mode_clone.clone();
                meta.analysis_config.batch_size = batch_sz;
                meta.analysis_config.max_parallel_workers = workers;
                meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let _ = write_skill_meta(&skill_dir_clone, &meta);
            }
            return;
        }

        // Group by dimension
        let mut by_dimension: HashMap<String, Vec<&BatchAnalysisResult>> = HashMap::new();
        for r in &all_results {
            by_dimension.entry(r.dimension.clone()).or_default().push(r);
        }

        let mut all_kb_entries: Vec<(String, Vec<SkillKBEntry>)> = Vec::new();
        let mut capability_scores: HashMap<String, f64> = HashMap::new();
        let total_dims = by_dimension.len();

        for (dim_idx, (dim_id, batch_results)) in by_dimension.iter().enumerate() {
            let dim_name = selected_dims
                .iter()
                .find(|d| d.id == *dim_id)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| dim_id.clone());

            // Update phase detail
            {
                let mut s = state.lock().await;
                s.progress.phase_detail =
                    format!("合成维度: {} ({}/{})", dim_name, dim_idx + 1, total_dims);
                let _ = app_clone.emit(
                    "skill-analysis-progress",
                    serde_json::to_string(&s.progress).unwrap_or_default(),
                );
            }

            // Collect all patterns for this dimension
            let all_patterns: Vec<&ExtractedPattern> = batch_results
                .iter()
                .flat_map(|r| r.patterns.iter())
                .collect();

            if all_patterns.is_empty() {
                continue;
            }

            // If there are many patterns, use LLM to synthesize; otherwise use directly
            let final_patterns: Vec<ExtractedPattern> = if all_patterns.len() > 8 {
                // Call LLM for synthesis (with 120s timeout)
                let patterns_json = serde_json::to_string(&all_patterns).unwrap_or_default();
                let synthesis_prompt = PROMPT_SYNTHESIS.replace("{dimension}", &dim_name);

                let body = build_chat_completion_body(
                    model.clone(),
                    serde_json::json!([
                        {"role": "system", "content": synthesis_prompt},
                        {"role": "user", "content": format!("请合并以下写作模式分析结果，以json格式输出：\n{}", patterns_json)}
                    ]),
                    0.3,
                    output_max_tokens,
                    false,
                    Some(serde_json::json!({"type": "json_object"})),
                );

                let resp = tokio::time::timeout(
                    std::time::Duration::from_secs(120),
                    client
                        .post(&api_url)
                        .header("Authorization", format!("Bearer {}", api_key))
                        .header("Content-Type", "application/json")
                        .json(&body)
                        .send(),
                )
                .await;

                match resp {
                    Ok(Ok(r)) if r.status().is_success() => {
                        if let Ok(json) = r.json::<serde_json::Value>().await {
                            if let Some(content) = json["choices"][0]["message"]["content"].as_str()
                            {
                                if let Ok(parsed) =
                                    serde_json::from_str::<serde_json::Value>(content)
                                {
                                    let synthesized = parse_patterns_from_json(&parsed);
                                    if synthesized.is_empty() {
                                        all_patterns.into_iter().cloned().collect()
                                    } else {
                                        synthesized
                                    }
                                } else {
                                    all_patterns.into_iter().cloned().collect()
                                }
                            } else {
                                all_patterns.into_iter().cloned().collect()
                            }
                        } else {
                            all_patterns.into_iter().cloned().collect()
                        }
                    }
                    Ok(Ok(r)) => {
                        eprintln!(
                            "[skill_analysis] Synthesis LLM error for {}: HTTP {}",
                            dim_id,
                            r.status()
                        );
                        all_patterns.into_iter().cloned().collect()
                    }
                    Ok(Err(e)) => {
                        eprintln!(
                            "[skill_analysis] Synthesis LLM request error for {}: {}",
                            dim_id, e
                        );
                        all_patterns.into_iter().cloned().collect()
                    }
                    Err(_) => {
                        eprintln!(
                            "[skill_analysis] Synthesis LLM timeout for {} (120s)",
                            dim_id
                        );
                        all_patterns.into_iter().cloned().collect()
                    }
                }
            } else {
                all_patterns.into_iter().cloned().collect()
            };

            // Convert to KB entries
            let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
            let kb_entries: Vec<SkillKBEntry> = final_patterns
                .iter()
                .map(|p| SkillKBEntry {
                    id: Uuid::new_v4().to_string(),
                    category: dim_id.clone(),
                    name: p.name.clone(),
                    description: p.description.clone(),
                    exemplary_passages: p
                        .exemplary_passages
                        .iter()
                        .cloned()
                        .map(normalize_exemplary_passage)
                        .collect(),
                    source_novel_id: novel_id_clone.clone(),
                    source_chapters: source_chapters_for_pattern(p),
                    dimension: dim_id.clone(),
                    applicable_scenes: p.applicable_scenes.clone(),
                    execution_instruction_template: p.execution_instruction_template.clone(),
                    tags: p.applicable_scenes.clone(),
                    quality_score: p.quality_score,
                    created_at: now.clone(),
                })
                .collect();

            // Calculate capability score for this dimension
            let avg_quality = if kb_entries.is_empty() {
                0.0
            } else {
                kb_entries.iter().map(|e| e.quality_score).sum::<f64>() / kb_entries.len() as f64
            };
            let count_factor = (kb_entries.len() as f64 / 5.0).min(1.0);
            capability_scores.insert(dim_id.clone(), avg_quality * 0.7 + count_factor * 0.3);

            all_kb_entries.push((dim_id.clone(), kb_entries));
        }

        // Write KB entries
        for (dim_id, entries) in &all_kb_entries {
            // Merge with existing entries
            let mut existing = read_skill_kb(&skill_dir_clone, dim_id);
            existing.extend(entries.clone());
            let _ = write_skill_kb(&skill_dir_clone, dim_id, &existing);
        }
        {
            let mut s = state.lock().await;
            set_stage_status(
                &mut s.progress,
                "stage_4_kb",
                "done",
                "Skill KB 已写入知识库",
            );
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }
        {
            let mut s = state.lock().await;
            set_stage_status(
                &mut s.progress,
                "stage_5_indexes",
                "running",
                "正在生成场景、情绪、叙事功能和角色关系索引...",
            );
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        let index_result = refresh_generated_skill_indexes(&skill_dir_clone);
        {
            let mut s = state.lock().await;
            match &index_result {
                Ok(indexes) => set_stage_status(
                    &mut s.progress,
                    "stage_5_indexes",
                    "done",
                    format!("已生成 {} 个检索索引", indexes.len()),
                ),
                Err(err) => set_stage_status(
                    &mut s.progress,
                    "stage_5_indexes",
                    "error",
                    format!("索引生成失败: {}", err),
                ),
            }
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        // Generate overall style summary
        {
            let mut s = state.lock().await;
            s.progress.phase = "summarizing".into();
            s.progress.phase_detail = "正在生成整体风格总结...".into();
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        let thin_read_for_summary = read_yaml_or_default::<ThinReadSummary>(&thin_read_path(
            &skill_dir_clone,
            &novel_id_clone,
        ));
        let rolling_memory_for_summary = load_rolling_memory(&skill_dir_clone, &novel_id_clone);
        let summary_text = build_style_summary_source(
            &thin_read_for_summary,
            &rolling_memory_for_summary,
            &all_kb_entries,
        );
        let fallback_style_summary = deterministic_global_skill_summary(
            &thin_read_for_summary,
            &rolling_memory_for_summary,
            &all_kb_entries,
        );
        let _ = write_yaml_file(
            &analysis_stage_path(
                &skill_dir_clone,
                &novel_id_clone,
                "stage_3_style_source.yaml",
            ),
            &serde_json::json!({
                "schema_version": 1,
                "source": summary_text,
                "generated_at": Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            }),
            "全局综合来源",
        );
        let summary_body = build_chat_completion_body(
            model,
            serde_json::json!([
                {"role": "system", "content": PROMPT_STYLE_SUMMARY},
                {"role": "user", "content": format!("Build Stage 3 global synthesis as JSON from this analysis data:\n{}", summary_text)}
            ]),
            0.3,
            output_max_tokens,
            false,
            Some(serde_json::json!({"type": "json_object"})),
        );

        let style_summary = match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            client
                .post(&api_url)
                .header("Authorization", format!("Bearer {}", api_key))
                .header("Content-Type", "application/json")
                .json(&summary_body)
                .send(),
        )
        .await
        {
            Ok(Ok(r)) if r.status().is_success() => {
                if let Ok(json) = r.json::<serde_json::Value>().await {
                    if let Some(content) = json["choices"][0]["message"]["content"].as_str() {
                        serde_json::from_str::<SkillSummary>(content)
                            .unwrap_or_else(|_| fallback_style_summary.clone())
                    } else {
                        fallback_style_summary.clone()
                    }
                } else {
                    fallback_style_summary.clone()
                }
            }
            Ok(Ok(r)) => {
                eprintln!("[skill_analysis] Summary LLM error: HTTP {}", r.status());
                fallback_style_summary.clone()
            }
            Ok(Err(e)) => {
                eprintln!("[skill_analysis] Summary LLM request error: {}", e);
                fallback_style_summary.clone()
            }
            Err(_) => {
                eprintln!("[skill_analysis] Summary LLM timeout (120s)");
                fallback_style_summary.clone()
            }
        };
        let style_summary =
            merge_skill_summary_with_fallback(style_summary, fallback_style_summary);
        let _ = write_skill_summary(&skill_dir_clone, &style_summary);
        {
            let mut s = state.lock().await;
            set_stage_status(
                &mut s.progress,
                "stage_3_global",
                "done",
                "全局综合和整体风格总结已完成",
            );
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }

        // Update skill meta
        if let Ok(mut meta) = read_skill_meta(&skill_dir_clone) {
            meta.status = "ready".into();
            meta.analysis_config.schema_version = default_analysis_schema_version();
            meta.analysis_config.analysis_mode = active_analysis_mode_clone;
            meta.analysis_config.batch_size = batch_sz;
            meta.analysis_config.max_parallel_workers = workers;
            meta.capability_scores = capability_scores;
            meta.dimensions = selected_dims.iter().map(|d| d.id.clone()).collect();
            meta.updated_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
            let _ = write_skill_meta(&skill_dir_clone, &meta);
        }

        // Update progress to done
        {
            let mut s = state.lock().await;
            s.progress.phase = "done".into();
            let failed = s.progress.failed_tasks;
            s.progress.phase_detail = if failed > 0 {
                format!("分析完成，{} 个批次失败", failed)
            } else {
                "分析完成".into()
            };
            let _ = app_clone.emit(
                "skill-analysis-progress",
                serde_json::to_string(&s.progress).unwrap_or_default(),
            );
        }
        let _ = app_clone.emit("skill-analysis-done", skill_id_clone.clone());

        // Keep state for 60 seconds so UI can show final result, then clean up
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        {
            let mut states = get_analysis_states().lock().await;
            states.remove(&skill_id_clone);
        }
    });

    Ok(GenericResult {
        success: true,
        data: Some("分析已启动".into()),
        error: None,
    })
}

#[tauri::command]
pub async fn get_analysis_progress(skill_id: String) -> Result<AnalysisProgress, String> {
    let states = get_analysis_states().lock().await;
    if let Some(state) = states.get(&skill_id) {
        let s = state.lock().await;
        Ok(s.progress.clone())
    } else {
        Ok(AnalysisProgress {
            analysis_mode: default_analysis_mode(),
            stage_statuses: Vec::new(),
            total_tasks: 0,
            completed_tasks: 0,
            failed_tasks: 0,
            current_workers: Vec::new(),
            discovered_techniques: 0,
            latest_technique: String::new(),
            phase: "idle".into(),
            phase_detail: String::new(),
        })
    }
}

#[tauri::command]
pub async fn cancel_skill_analysis(skill_id: String) -> Result<GenericResult, String> {
    let states = get_analysis_states().lock().await;
    if let Some(state) = states.get(&skill_id) {
        let s = state.lock().await;
        s.cancelled.store(true, Ordering::Relaxed);
        Ok(GenericResult {
            success: true,
            data: Some("取消信号已发送".into()),
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到分析任务".into()),
        })
    }
}

#[tauri::command]
pub async fn preview_skill_analysis_artifact(
    app: tauri::AppHandle,
    skill_id: String,
    artifact_path: String,
) -> Result<GenericResult, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let artifact = validate_skill_artifact_path(&skill_dir, &artifact_path)?;
    let preview = if artifact.is_dir() {
        preview_analysis_artifact_dir(&artifact, 80)?
    } else {
        preview_analysis_artifact_file(&artifact, 20_000)?
    };
    let data =
        serde_json::to_string(&preview).map_err(|e| format!("序列化阶段产物预览失败: {}", e))?;

    Ok(GenericResult {
        success: true,
        data: Some(data),
        error: None,
    })
}

// ============================================================
// Phase 4: Skill KB CRUD & Search
// ============================================================

#[tauri::command]
pub async fn list_skill_kb_entries(
    app: tauri::AppHandle,
    skill_id: String,
    category: Option<String>,
) -> Result<Vec<SkillKBEntry>, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    if let Some(cat) = category {
        Ok(read_skill_kb(&skill_dir, &cat))
    } else {
        Ok(read_all_skill_kb_entries(&skill_dir))
    }
}

#[tauri::command]
pub async fn search_skill_kb(
    app: tauri::AppHandle,
    skill_id: String,
    query: String,
    category: Option<String>,
) -> Result<Vec<SkillKBEntry>, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let entries = if let Some(cat) = category {
        read_skill_kb(&skill_dir, &cat)
    } else {
        read_all_skill_kb_entries(&skill_dir)
    };

    let query_lower = query.to_lowercase();
    let keywords: Vec<&str> = query_lower
        .split(|c: char| c.is_whitespace() || c == '，' || c == '、' || c == ',')
        .filter(|s| s.len() >= 2)
        .collect();
    let mut scored: Vec<(usize, SkillKBEntry)> = entries
        .into_iter()
        .filter_map(|entry| {
            score_skill_entry(&entry, &query_lower, &keywords).map(|score| (score, entry))
        })
        .collect();

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0).then(
            b.1.quality_score
                .partial_cmp(&a.1.quality_score)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    Ok(scored.into_iter().map(|(_, e)| e).collect())
}

#[tauri::command]
pub async fn add_skill_kb_entry(
    app: tauri::AppHandle,
    skill_id: String,
    category: String,
    name: String,
    description: String,
    dimension: String,
    tags: Option<Vec<String>>,
) -> Result<SkillKBEntry, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let tags_value = tags.unwrap_or_default();
    let instruction = default_execution_instruction_template(&name, &description, &tags_value);
    let entry = SkillKBEntry {
        id: Uuid::new_v4().to_string(),
        category: category.clone(),
        name,
        description,
        exemplary_passages: Vec::new(),
        source_novel_id: String::new(),
        source_chapters: Vec::new(),
        dimension,
        applicable_scenes: tags_value.clone(),
        execution_instruction_template: instruction,
        tags: tags_value,
        quality_score: 0.5,
        created_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    };

    let mut entries = read_skill_kb(&skill_dir, &category);
    entries.push(entry.clone());
    write_skill_kb(&skill_dir, &category, &entries)?;
    let _ = refresh_generated_skill_indexes(&skill_dir);
    Ok(entry)
}

#[tauri::command]
pub async fn update_skill_kb_entry(
    app: tauri::AppHandle,
    skill_id: String,
    entry_id: String,
    category: String,
    name: Option<String>,
    description: Option<String>,
    tags: Option<Vec<String>>,
    quality_score: Option<f64>,
) -> Result<GenericResult, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let mut entries = read_skill_kb(&skill_dir, &category);
    if let Some(entry) = entries.iter_mut().find(|e| e.id == entry_id) {
        if let Some(n) = name {
            entry.name = n;
        }
        if let Some(d) = description {
            entry.description = d;
        }
        if let Some(t) = tags {
            entry.applicable_scenes = t.clone();
            entry.tags = t;
        }
        if let Some(q) = quality_score {
            entry.quality_score = q;
        }
        write_skill_kb(&skill_dir, &category, &entries)?;
        let _ = refresh_generated_skill_indexes(&skill_dir);
        Ok(GenericResult {
            success: true,
            data: None,
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到条目".into()),
        })
    }
}

#[tauri::command]
pub async fn delete_skill_kb_entry(
    app: tauri::AppHandle,
    skill_id: String,
    entry_id: String,
    category: String,
) -> Result<GenericResult, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let mut entries = read_skill_kb(&skill_dir, &category);
    let orig_len = entries.len();
    entries.retain(|e| e.id != entry_id);
    if entries.len() < orig_len {
        write_skill_kb(&skill_dir, &category, &entries)?;
        let _ = refresh_generated_skill_indexes(&skill_dir);
        Ok(GenericResult {
            success: true,
            data: None,
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到条目".into()),
        })
    }
}

// ============================================================
// Phase 4: Skill Index CRUD
// ============================================================

#[tauri::command]
pub async fn list_skill_indexes(
    app: tauri::AppHandle,
    skill_id: String,
) -> Result<Vec<SkillIndex>, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    refresh_generated_skill_indexes(&skill_dir).or_else(|_| Ok(read_skill_indexes(&skill_dir)))
}

#[tauri::command]
pub async fn create_skill_index(
    app: tauri::AppHandle,
    skill_id: String,
    name: String,
    description: String,
    entry_ids: Vec<String>,
    auto_tags: Option<Vec<String>>,
) -> Result<SkillIndex, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let index = SkillIndex {
        id: Uuid::new_v4().to_string(),
        index_type: "custom".into(),
        name,
        description,
        entry_ids,
        auto_tags: auto_tags.unwrap_or_default(),
        query_terms: Vec::new(),
        generated: false,
        updated_at: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
    };
    let mut indexes = read_skill_indexes(&skill_dir);
    indexes.push(index.clone());
    write_skill_indexes(&skill_dir, &indexes)?;
    Ok(index)
}

#[tauri::command]
pub async fn query_skill_index(
    app: tauri::AppHandle,
    skill_id: String,
    index_id: String,
) -> Result<Vec<SkillKBEntry>, String> {
    let skill_dir = get_skill_dir(&app, &skill_id)?;
    let indexes = read_skill_indexes(&skill_dir);
    let index = indexes
        .iter()
        .find(|i| i.id == index_id)
        .ok_or_else(|| "未找到索引".to_string())?;

    let all_entries = read_all_skill_kb_entries(&skill_dir);

    let mut results: Vec<SkillKBEntry> = all_entries
        .into_iter()
        .filter(|entry| entry_matches_index(entry, index))
        .collect();

    results.sort_by(|a, b| {
        b.quality_score
            .partial_cmp(&a.quality_score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(results)
}

// ============================================================
// Phase 6: Internal query functions for agent tools
// ============================================================

/// Project samples contain actual prose, including chapter titles. Validate
/// them before ranking or limiting results in both writing skill paths.
fn writing_skill_entries(
    skill_dir: &Path,
    skill_id: &str,
    category: Option<&str>,
    project_path: &str,
    scope: &StoryScope,
) -> Vec<SkillKBEntry> {
    let mut entries = match category {
        Some(category) => read_skill_kb(skill_dir, category),
        None => read_all_skill_kb_entries(skill_dir),
    };
    let project_id = project_style_skill_id(project_path);
    entries.retain(|entry| {
        if !entry.source_novel_id.starts_with("project_style_")
            && !entry.id.starts_with("project_style_")
        {
            // External craft rules and author-entered rules carry no samples
            // from the current manuscript.
            return !skill_id.starts_with("project_style_")
                || (entry.source_novel_id.is_empty() && entry.exemplary_passages.is_empty());
        }
        if skill_id != project_id || entry.source_novel_id != project_id {
            return false;
        }
        // The saved number is book-wide and can be stale after reordering.
        // Require an unambiguous, visible title and the original source hash.
        let ([chapter_no], Some(title)) = (
            entry.source_chapters.as_slice(),
            entry.name.strip_prefix("本书风格样本："),
        ) else {
            return false;
        };
        let Some(chapter) = scope
            .chapter_rank(title)
            .and_then(|rank| rank.checked_sub(1))
            .and_then(|index| scope.chapters.get(index))
        else {
            return false;
        };
        let path = Path::new(project_path)
            .join("chapters")
            .join(&chapter.volume)
            .join(&chapter.filename);
        std::fs::read_to_string(path).is_ok_and(|text| {
            *chapter_no > 0
                && entry.id == project_sample_id(project_path, title, *chapter_no, &text)
        })
    });
    entries
}

/// Query skill KB entries matching a query across multiple skills
pub fn query_writing_skill_internal(
    app: &tauri::AppHandle,
    skill_ids: &[String],
    query: &str,
    category: Option<&str>,
    project_path: &str,
    scope: &StoryScope,
) -> Result<Vec<SkillKBEntry>, String> {
    if skill_ids.is_empty() {
        return Err("没有激活的写作技能。请先在写作页面选择技能。".into());
    }
    if query.trim().is_empty() {
        return Err(
            "查询内容为空。请提供具体的查询关键词，如'战斗场景描写'、'对话节奏'等。".into(),
        );
    }

    let query_lower = query.to_lowercase();
    // Split query into individual keywords for fuzzy matching
    let keywords: Vec<&str> = query_lower
        .split(|c: char| c.is_whitespace() || c == '，' || c == '、' || c == ',')
        .filter(|s| s.len() >= 2) // skip single chars
        .collect();

    let mut index_lookup: HashMap<String, usize> = HashMap::new();
    let mut scored_results: Vec<(usize, SkillKBEntry)> = Vec::new();

    for skill_id in skill_ids {
        let skill_dir = get_skill_dir(app, skill_id)?;
        // Project-wide auto tags can be derived from later chapters too.
        let indexes = if skill_id.starts_with("project_style_") {
            Vec::new()
        } else {
            read_skill_indexes(&skill_dir)
        };
        let matched_index_ids: HashSet<String> = indexes
            .iter()
            .filter(|index| {
                let index_text = merge_index_terms(
                    std::iter::once(index.name.clone())
                        .chain(std::iter::once(index.description.clone()))
                        .chain(index.auto_tags.clone())
                        .chain(index.query_terms.clone()),
                )
                .join(" ");
                index_text.contains(&query_lower)
                    || keywords.iter().any(|kw| index_text.contains(*kw))
            })
            .map(|index| index.id.clone())
            .collect();
        let entries = writing_skill_entries(&skill_dir, skill_id, category, project_path, scope);

        for e in entries {
            let mut best_score = score_skill_entry(&e, &query_lower, &keywords);
            for index in indexes
                .iter()
                .filter(|index| matched_index_ids.contains(&index.id))
            {
                if entry_matches_index(&e, index) {
                    best_score = Some(best_score.unwrap_or(8).min(1));
                    index_lookup.insert(e.id.clone(), 1);
                }
            }
            if let Some(score) = best_score {
                let index_bonus = index_lookup.get(&e.id).copied().unwrap_or(0);
                scored_results.push((score.saturating_sub(index_bonus), e));
            }
        }
    }

    scored_results.sort_by(|a, b| {
        a.0.cmp(&b.0).then(
            b.1.quality_score
                .partial_cmp(&a.1.quality_score)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });

    let results: Vec<SkillKBEntry> = scored_results
        .into_iter()
        .map(|(_, e)| e)
        .take(10)
        .collect();
    Ok(results)
}

pub fn top_writing_skill_entries_internal(
    app: &tauri::AppHandle,
    skill_ids: &[String],
    category: Option<&str>,
    limit: usize,
    project_path: &str,
    scope: &StoryScope,
) -> Result<Vec<SkillKBEntry>, String> {
    if skill_ids.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    for skill_id in skill_ids {
        let skill_dir = get_skill_dir(app, skill_id)?;
        entries.extend(writing_skill_entries(
            &skill_dir,
            skill_id,
            category,
            project_path,
            scope,
        ));
    }

    entries.sort_by(|a, b| {
        b.quality_score
            .partial_cmp(&a.quality_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.source_chapters.len().cmp(&a.source_chapters.len()))
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(limit);
    Ok(entries)
}

/// Get style guide summary for a skill
/// If skill_id is empty, uses the first available skill from skill_ids
pub fn get_writing_style_guide_internal(
    app: &tauri::AppHandle,
    skill_id: &str,
) -> Result<String, String> {
    if skill_id.is_empty() {
        return Err("skill_id 为空。请传入正确的技能ID。可用的技能ID已在系统提示中列出（skill_id=xxx格式）。".into());
    }
    let skill_dir = get_skill_dir(app, skill_id)?;
    let meta = read_skill_meta(&skill_dir)?;
    let summary = read_skill_summary(&skill_dir);

    let result = serde_json::json!({
        "skill_name": meta.name,
        "description": meta.description,
        "schema_version": summary.schema_version,
        "overall_style": summary.overall_style,
        "core_characteristics": summary.core_characteristics,
        "strengths": summary.strengths,
        "suitable_genres": summary.suitable_genres,
        "style_portrait": summary.style_portrait,
        "pacing_model": summary.pacing_model,
        "emotion_modules": summary.emotion_modules,
        "character_methods": summary.character_methods,
        "dialogue_methods": summary.dialogue_methods,
        "ending_hook_model": summary.ending_hook_model,
        "banned_writing_patterns": summary.banned_writing_patterns,
        "sentence_rhythm": summary.sentence_rhythm,
        "paragraph_texture": summary.paragraph_texture,
        "punctuation_habits": summary.punctuation_habits,
        "diction_lexicon": summary.diction_lexicon,
        "imagery_motifs": summary.imagery_motifs,
        "narrative_distance": summary.narrative_distance,
        "dialogue_fingerprint": summary.dialogue_fingerprint,
        "scene_entry_exit": summary.scene_entry_exit,
        "transition_formulas": summary.transition_formulas,
        "prose_do_rules": summary.prose_do_rules,
        "prose_avoid_rules": summary.prose_avoid_rules,
        "micro_examples": summary.micro_examples,
        "capability_scores": meta.capability_scores,
    });

    serde_json::to_string_pretty(&result).map_err(|e| format!("序列化失败: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_boundary(chapter_index: usize, content: &str) -> ChapterBoundary {
        ChapterBoundary {
            chapter_id: format!("ch_{:04}", chapter_index),
            filename: format!("{:03}.txt", chapter_index),
            chapter_index,
            title: format!("第{}章", chapter_index),
            char_count: content.chars().count(),
            start_offset: 0,
            end_offset: content.chars().count(),
            confidence: 1.0,
            content_hash: stable_content_hash(content),
        }
    }

    fn test_chapters(char_counts: &[usize]) -> Vec<(ChapterBoundary, String)> {
        char_counts
            .iter()
            .enumerate()
            .map(|(index, count)| {
                let content = "风".repeat(*count);
                (test_boundary(index + 1, &content), content)
            })
            .collect()
    }

    fn test_kb_entry(
        dimension: &str,
        name: &str,
        instruction: &str,
        score: f64,
        chapter: usize,
    ) -> SkillKBEntry {
        SkillKBEntry {
            id: format!("{}-{}", dimension, chapter),
            category: dimension.to_string(),
            name: name.to_string(),
            description: format!("{} principle from source chapter {}", name, chapter),
            exemplary_passages: Vec::new(),
            source_novel_id: "novel-1".into(),
            source_chapters: vec![chapter],
            dimension: dimension.to_string(),
            applicable_scenes: vec!["chapter execution".into()],
            execution_instruction_template: instruction.to_string(),
            tags: Vec::new(),
            quality_score: score,
            created_at: String::new(),
        }
    }

    fn test_kb_entry_with_passage(
        dimension: &str,
        name: &str,
        instruction: &str,
        score: f64,
        chapter: usize,
        passage: &str,
    ) -> SkillKBEntry {
        let mut entry = test_kb_entry(dimension, name, instruction, score, chapter);
        entry.exemplary_passages = vec![ExemplaryPassage {
            text: passage.into(),
            chapter,
            context: "source scene".into(),
            technique_notes: "shows sentence rhythm and scene pressure".into(),
        }];
        entry
    }

    #[test]
    fn skill_budget_uses_long_context_with_large_output_and_headroom() {
        let (context, output, prompt, safety, input) =
            calc_skill_input_budget_tokens(Some(128_000), true, 300_000, 10);

        assert_eq!(context, 1_000_000);
        assert_eq!(output, 300_000);
        assert!(safety >= 200_000);
        assert!(prompt >= 44_000);
        assert!(input < 500_000);
        assert!(input > 400_000);
        assert!(output + prompt + safety + input <= context);
    }

    #[test]
    fn skill_budget_clamps_output_for_small_context() {
        let (context, output, prompt, safety, input) =
            calc_skill_input_budget_tokens(Some(32_000), false, 300_000, 10);

        assert_eq!(context, 32_000);
        assert!(output < 300_000);
        assert!(input >= SKILL_MIN_INPUT_BUDGET_TOKENS);
        assert!(output + prompt + safety + input <= context);
    }

    #[test]
    fn skill_planner_packs_multiple_chapters_when_budget_allows() {
        let chapters = test_chapters(&[5_000, 5_000, 5_000, 5_000, 5_000]);
        let (plan, work_items) = build_skill_analysis_budget_plan(
            "novel-1",
            ANALYSIS_MODE_COHERENT_SERIAL,
            &chapters,
            Some(1_000_000),
            true,
            32_000,
            3,
            SKILL_AUTO_MAX_CHAPTERS_PER_BATCH,
        );

        assert_eq!(plan.batches.len(), 1);
        assert_eq!(work_items.len(), 1);
        assert_eq!(plan.batches[0].start_chapter, 1);
        assert_eq!(plan.batches[0].end_chapter, 5);
        assert_eq!(work_items[0].chapter_texts.len(), 5);
    }

    #[test]
    fn skill_planner_starts_new_batch_before_budget_overflow() {
        let chapters = test_chapters(&[11_000, 11_000, 11_000]);
        let (plan, work_items) = build_skill_analysis_budget_plan(
            "novel-1",
            ANALYSIS_MODE_COHERENT_SERIAL,
            &chapters,
            Some(96_000),
            false,
            12_000,
            2,
            SKILL_AUTO_MAX_CHAPTERS_PER_BATCH,
        );

        assert!(plan.batches.len() >= 2);
        assert_eq!(work_items.first().unwrap().chapter_texts.len(), 1);
        assert!(plan.batches.iter().all(|batch| batch.estimated_text_tokens
            <= work_items[batch.batch_index].input_budget_tokens
            || batch.chapter_count == 1));
    }

    #[test]
    fn skill_cache_requires_matching_batch_fingerprint() {
        let chapters = test_chapters(&[1_000, 1_200]);
        let (_, work_items) = build_skill_analysis_budget_plan(
            "novel-1",
            ANALYSIS_MODE_COHERENT_SERIAL,
            &chapters,
            Some(128_000),
            false,
            32_000,
            2,
            SKILL_AUTO_MAX_CHAPTERS_PER_BATCH,
        );
        let item = &work_items[0];
        let matching = BatchAnalysisResult {
            batch_index: item.batch_index,
            batch_fingerprint: item.fingerprint.clone(),
            start_chapter: 1,
            end_chapter: 2,
            chapter_hashes: batch_chapter_hashes(&item.chapter_texts),
            dimension: "narrative_voice".into(),
            patterns: Vec::new(),
        };
        let stale = BatchAnalysisResult {
            batch_fingerprint: "old".into(),
            ..matching.clone()
        };

        let signature = work_item_signature(item);

        assert!(cached_batch_matches_signature(&matching, &signature));
        assert!(!cached_batch_matches_signature(&stale, &signature));
    }

    #[test]
    fn truncate_to_estimated_tokens_leaves_visible_headroom() {
        let text = "段".repeat(1_000);
        let (truncated, did_truncate) = truncate_to_estimated_tokens(&text, 160);

        assert!(did_truncate);
        assert!(truncated.chars().count() < text.chars().count());
        assert!(truncated.contains("已按上下文预算截断"));
    }

    #[test]
    fn rolling_update_fallback_uses_source_text_not_placeholder() {
        let content = "猛虎扑出，刀光压住院门。众人退后，主角却反手扣住刀柄，逼得对手露出破绽。章尾酒坛碎裂，旧案线索浮出水面。";
        let chapters = vec![(test_boundary(212, content), content.to_string())];

        let update = fallback_rolling_update(&chapters, &[]);

        assert_eq!(update.chapter_summaries.len(), 1);
        assert!(!update.chapter_summaries[0]
            .summary
            .contains("具体情节以源章节为准"));
        assert!(update.chapter_summaries[0].summary.contains("猛虎扑出"));
        assert!(!update.chapter_summaries[0].mood.is_empty());
    }

    #[test]
    fn parse_rolling_update_replaces_placeholder_summaries() {
        let content =
            "兔目前，街角骤然安静。刀客递出酒壶，却在壶底藏下一枚旧印，逼出王侯府的暗线。";
        let chapters = vec![(test_boundary(213, content), content.to_string())];
        let value = serde_json::json!({
            "rolling_update": {
                "chapter_summaries": [{
                    "chapter": 213,
                    "title": "第213章 兔目前",
                    "summary": "已读第213章《第213章 兔目前》，本章具体情节以源章节为准。",
                    "mood": ""
                }]
            }
        });

        let (update, quality) = parse_rolling_update(&value, &chapters, &[]);

        assert_eq!(quality, RollingUpdateQuality::DeterministicFallback);
        assert!(update.chapter_summaries[0].summary.contains("兔目前"));
        assert!(!update.chapter_summaries[0]
            .summary
            .contains("具体情节以源章节为准"));
    }

    #[test]
    fn parse_rolling_update_fills_missing_chapters_per_batch() {
        let first = "第一场交锋后，主角以退为进，借酒局探出敌方的身份。";
        let second = "第二场转入夜雨，信物被调包，章尾留下新的追杀线索。";
        let chapters = vec![
            (test_boundary(214, first), first.to_string()),
            (test_boundary(215, second), second.to_string()),
        ];
        let value = serde_json::json!({
            "rolling_update": {
                "chapter_summaries": [{
                    "chapter": 214,
                    "title": "第214章 有刀有酒",
                    "summary": "酒局中以退为进，试探敌方身份。",
                    "mood": "试探推进"
                }]
            }
        });

        let (update, quality) = parse_rolling_update(&value, &chapters, &[]);

        assert_eq!(quality, RollingUpdateQuality::DeterministicFallback);
        assert_eq!(update.chapter_summaries.len(), 2);
        assert!(update
            .chapter_summaries
            .iter()
            .any(|summary| summary.chapter_index == 215
                && summary.summary.contains("第二场转入夜雨")));
    }

    #[test]
    fn analysis_config_defaults_to_coherent_serial_schema_v2() {
        let config = AnalysisConfig::default();

        assert_eq!(config.schema_version, 2);
        assert_eq!(config.analysis_mode, ANALYSIS_MODE_COHERENT_SERIAL);
        assert_eq!(config.batch_size, 1);
        assert_eq!(config.max_parallel_workers, 1);
        assert!(!config.analysis_dimensions.is_empty());
    }

    #[test]
    fn normalize_analysis_mode_keeps_only_supported_modes() {
        assert_eq!(
            normalize_analysis_mode(Some(ANALYSIS_MODE_FAST_PARALLEL)),
            ANALYSIS_MODE_FAST_PARALLEL
        );
        assert_eq!(
            normalize_analysis_mode(Some("unknown")),
            ANALYSIS_MODE_COHERENT_SERIAL
        );
        assert_eq!(normalize_analysis_mode(None), ANALYSIS_MODE_COHERENT_SERIAL);
    }

    #[test]
    fn chapter_boundary_table_records_stage_zero_metadata() {
        let chapters = vec![
            (
                "第一章 开端".to_string(),
                "第一章 开端\n正文内容一".repeat(40),
            ),
            (
                "第二章 转折".to_string(),
                "第二章 转折\n正文内容二".repeat(40),
            ),
        ];

        let table =
            build_chapter_boundary_table("novel-1", "book.txt", &chapters, "第X章", "confirmed");

        assert_eq!(table.schema_version, 1);
        assert_eq!(table.status, "confirmed");
        assert_eq!(table.total_chapters, 2);
        assert_eq!(table.chapters[0].filename, "001.txt");
        assert_eq!(table.chapters[0].chapter_index, 1);
        assert_eq!(table.chapters[0].title, "第一章 开端");
        assert!(table.chapters[0].char_count > 0);
        assert_eq!(table.chapters[1].start_offset, table.chapters[0].end_offset);
        assert!(table.chapters[0].confidence >= 0.78);
        assert!(table.chapters[0].chapter_id.starts_with("ch_0001_"));
    }

    #[test]
    fn style_summary_source_uses_stage_artifacts_and_dimension_samples() {
        let thin = ThinReadSummary {
            schema_version: 1,
            novel_id: "novel-1".into(),
            mainline_overview: "主线薄读".into(),
            style_draft: vec!["风格初稿".into()],
            ..Default::default()
        };
        let rolling = RollingMemory {
            schema_version: 1,
            novel_id: "novel-1".into(),
            style_observations: vec!["滚动风格观察".into()],
            local_techniques: vec!["滚动技巧".into()],
            ..Default::default()
        };
        let entries: Vec<SkillKBEntry> = (0..60)
            .map(|i| SkillKBEntry {
                id: format!("entry-{}", i),
                category: "narrative_voice".into(),
                name: format!("技巧{}", i),
                description: format!("描述{}", i),
                exemplary_passages: Vec::new(),
                source_novel_id: "novel-1".into(),
                source_chapters: vec![i + 1],
                dimension: "narrative_voice".into(),
                applicable_scenes: vec!["场景".into()],
                execution_instruction_template: format!("执行指令{}", i),
                tags: Vec::new(),
                quality_score: 0.8,
                created_at: String::new(),
            })
            .collect();

        let source =
            build_style_summary_source(&thin, &rolling, &[("narrative_voice".into(), entries)]);

        assert!(source.contains("主线薄读"));
        assert!(source.contains("滚动风格观察"));
        assert!(source.contains("技巧0"));
        assert!(source.contains("技巧15"));
        assert!(!source.contains("技巧16"));
        assert!(!source.contains("技巧50"));
    }

    #[test]
    fn deterministic_global_summary_builds_stage_three_modules() {
        let thin = ThinReadSummary {
            schema_version: 1,
            novel_id: "novel-1".into(),
            style_draft: vec!["cold clipped viewpoint".into()],
            genre_selling_points: vec!["political fantasy".into()],
            ..Default::default()
        };
        let rolling = RollingMemory {
            schema_version: 1,
            novel_id: "novel-1".into(),
            style_observations: vec!["emotion is shown through delayed reactions".into()],
            local_techniques: vec!["repeat a concrete object before a reveal".into()],
            ..Default::default()
        };
        let all_kb_entries = vec![
            (
                "pacing_rhythm".into(),
                vec![test_kb_entry_with_passage(
                    "pacing_rhythm",
                    "pressure pause",
                    "pause before the reversal, then shorten the next exchange",
                    0.9,
                    3,
                    "Rain tapped the sill. She did not answer at once; the blade stayed half an inch from the letter.",
                )],
            ),
            (
                "emotional_rendering".into(),
                vec![test_kb_entry(
                    "emotional_rendering",
                    "withheld grief",
                    "show grief through action failure instead of direct summary",
                    0.92,
                    4,
                )],
            ),
            (
                "character_description".into(),
                vec![test_kb_entry(
                    "character_description",
                    "choice-first portrait",
                    "reveal status by what the character refuses to do",
                    0.88,
                    5,
                )],
            ),
            (
                "dialogue_style".into(),
                vec![test_kb_entry(
                    "dialogue_style",
                    "loaded silence",
                    "let the second speaker answer the hidden threat, not the literal words",
                    0.87,
                    6,
                )],
            ),
            (
                "foreshadowing".into(),
                vec![test_kb_entry(
                    "foreshadowing",
                    "object hook",
                    "end on a changed object state that points to the next problem",
                    0.86,
                    7,
                )],
            ),
        ];

        let summary = deterministic_global_skill_summary(&thin, &rolling, &all_kb_entries);

        assert_eq!(summary.schema_version, 3);
        assert!(!summary.style_portrait.is_empty());
        assert!(summary
            .pacing_model
            .iter()
            .any(|item| item.contains("pause before")));
        assert!(summary
            .sentence_rhythm
            .iter()
            .any(|item| item.contains("句式节奏") || item.contains("pause before")));
        assert!(!summary.paragraph_texture.is_empty());
        assert!(!summary.punctuation_habits.is_empty());
        assert!(!summary.prose_do_rules.is_empty());
        assert_eq!(summary.micro_examples[0].source_chapter, 3);
        assert_eq!(summary.emotion_modules[0].source_chapters, vec![4]);
        assert!(summary.character_methods[0].execution_rules[0].contains("refuses"));
        assert!(summary.dialogue_methods[0].execution_rules[0].contains("hidden threat"));
        assert!(summary
            .ending_hook_model
            .iter()
            .any(|item| item.contains("changed object")));
        assert!(!summary.banned_writing_patterns.is_empty());
    }

    #[test]
    fn merge_skill_summary_with_fallback_preserves_llm_fields_and_fills_missing() {
        let llm_summary = SkillSummary {
            schema_version: 3,
            overall_style: "llm style".into(),
            style_portrait: vec!["llm portrait".into()],
            sentence_rhythm: vec!["llm sentence".into()],
            ..Default::default()
        };
        let fallback = SkillSummary {
            schema_version: 3,
            overall_style: "fallback style".into(),
            core_characteristics: vec!["fallback characteristic".into()],
            pacing_model: vec!["fallback pacing".into()],
            paragraph_texture: vec!["fallback paragraph".into()],
            punctuation_habits: vec!["fallback punctuation".into()],
            micro_examples: vec![SkillMicroExample {
                text: "sample".into(),
                technique: "technique".into(),
                transfer_rule: "transfer".into(),
                source_chapter: 9,
            }],
            emotion_modules: vec![SkillSummaryModule {
                title: "fallback emotion".into(),
                principles: vec!["principle".into()],
                execution_rules: vec!["execution".into()],
                source_chapters: vec![9],
            }],
            banned_writing_patterns: vec!["fallback ban".into()],
            ..Default::default()
        };

        let merged = merge_skill_summary_with_fallback(llm_summary, fallback);

        assert_eq!(merged.overall_style, "llm style");
        assert_eq!(merged.style_portrait, vec!["llm portrait"]);
        assert_eq!(merged.core_characteristics, vec!["fallback characteristic"]);
        assert_eq!(merged.pacing_model, vec!["fallback pacing"]);
        assert_eq!(merged.sentence_rhythm, vec!["llm sentence"]);
        assert_eq!(merged.paragraph_texture, vec!["fallback paragraph"]);
        assert_eq!(merged.punctuation_habits, vec!["fallback punctuation"]);
        assert_eq!(merged.micro_examples[0].source_chapter, 9);
        assert_eq!(merged.emotion_modules[0].title, "fallback emotion");
        assert_eq!(merged.banned_writing_patterns, vec!["fallback ban"]);
    }

    #[test]
    fn parse_patterns_preserves_execution_instruction_and_limits_passages() {
        let long_text = "很长的范文".repeat(80);
        let value = serde_json::json!({
            "patterns": [{
                "name": "压迫式留白",
                "description": "用克制细节制造压力",
                "exemplary_passages": [{
                    "text": long_text,
                    "chapter": 7,
                    "context": "审问场景",
                    "technique_notes": "通过短句和沉默推进"
                }],
                "source_chapters": [7],
                "applicable_scenes": ["审问", "对峙"],
                "execution_instruction_template": "本章对峙时，用短句、停顿和动作细节递进压力。",
                "quality_score": 0.9
            }]
        });

        let patterns = parse_patterns_from_json(&value);

        assert_eq!(patterns.len(), 1);
        assert_eq!(patterns[0].source_chapters, vec![7]);
        assert_eq!(
            patterns[0].execution_instruction_template,
            "本章对峙时，用短句、停顿和动作细节递进压力。"
        );
        assert!(patterns[0].exemplary_passages[0].text.chars().count() <= 181);
    }

    #[test]
    fn generated_skill_indexes_cover_scene_emotion_function_and_relationship() {
        let entries = vec![
            SkillKBEntry {
                id: "entry-1".into(),
                category: "emotional_rendering".into(),
                name: "压迫式对峙".into(),
                description: "用克制短句制造紧张和压迫感，并推动角色关系试探。".into(),
                exemplary_passages: Vec::new(),
                source_novel_id: "novel-1".into(),
                source_chapters: vec![7],
                dimension: "emotional_rendering".into(),
                applicable_scenes: vec!["审问".into(), "对峙".into()],
                execution_instruction_template: "本章对峙时，用短句、停顿和动作细节递进压力。"
                    .into(),
                tags: vec!["审问".into()],
                quality_score: 0.9,
                created_at: String::new(),
            },
            SkillKBEntry {
                id: "entry-2".into(),
                category: "foreshadowing".into(),
                name: "章尾钩子".into(),
                description: "在收束后追加一个伏笔钩子，形成下一章期待。".into(),
                exemplary_passages: Vec::new(),
                source_novel_id: "novel-1".into(),
                source_chapters: vec![8],
                dimension: "foreshadowing".into(),
                applicable_scenes: vec!["章尾".into()],
                execution_instruction_template: "本章结尾用物件异常制造伏笔。".into(),
                tags: vec!["伏笔".into()],
                quality_score: 0.8,
                created_at: String::new(),
            },
        ];

        let indexes = build_generated_skill_indexes(&entries);

        assert!(indexes
            .iter()
            .any(|i| i.index_type == "scene" && i.query_terms.contains(&"审问".into())));
        assert!(indexes
            .iter()
            .any(|i| i.index_type == "emotion" && i.query_terms.contains(&"紧张".into())));
        assert!(indexes.iter().any(
            |i| i.index_type == "narrative_function" && i.query_terms.contains(&"伏笔".into())
        ));
        assert!(indexes
            .iter()
            .any(|i| i.index_type == "character_relationship"
                && i.query_terms.contains(&"试探".into())));
        assert!(indexes
            .iter()
            .all(|i| i.generated && !i.updated_at.is_empty()));
    }

    #[test]
    fn skill_search_prioritizes_execution_instruction() {
        let entry = SkillKBEntry {
            id: "entry-1".into(),
            category: "dialogue_style".into(),
            name: "沉默递进".into(),
            description: "对话中减少解释。".into(),
            exemplary_passages: Vec::new(),
            source_novel_id: "novel-1".into(),
            source_chapters: vec![3],
            dimension: "dialogue_style".into(),
            applicable_scenes: vec!["对峙".into()],
            execution_instruction_template: "本章审问时，用短句和停顿推进压迫感。".into(),
            tags: vec!["对峙".into()],
            quality_score: 0.9,
            created_at: String::new(),
        };

        let keywords = vec!["审问", "压迫"];
        let score = score_skill_entry(&entry, "审问", &keywords);

        assert_eq!(score, Some(1));
    }

    #[test]
    fn writing_skills_exclude_current_future_ambiguous_and_rewritten_samples() {
        use crate::commands::agent_context::ChapterContextRequest;
        use crate::commands::story_scope::writing_scope;

        let dir = std::env::temp_dir().join(format!("style-scope-{}", Uuid::new_v4()));
        let path = dir.to_str().unwrap();
        let volume = dir.join("chapters/卷一");
        std::fs::create_dir_all(&volume).unwrap();
        let skill = project_style_skill_id(path);
        let category = "narrative_voice";
        let mut samples = Vec::new();
        for (index, title, text) in [
            (1, "第一章 风起", "他捡到一枚钥匙。"),
            (2, "第二章 追查", "本章旧稿"),
            (3, "第三章 父亲是主使", "信封内写着父亲的秘密。"),
        ] {
            std::fs::write(volume.join(format!("{title}.md")), text).unwrap();
            let name = format!("本书风格样本：{title}");
            let mut entry =
                test_kb_entry_with_passage(category, &name, "以动作开篇", 0.92, index, text);
            entry.id = project_sample_id(path, title, index, text);
            entry.source_novel_id = skill.clone();
            samples.push(entry);
        }
        let request = ChapterContextRequest {
            volume_title: Some("卷一".into()),
            chapter_index: Some(2),
            chapter_title: Some("第二章 追查".into()),
            ..Default::default()
        };
        let scope = writing_scope(path, &request);
        write_skill_kb(&dir, category, &samples).unwrap();
        for filter in [Some(category), None] {
            let visible = writing_skill_entries(&dir, &skill, filter, path, &scope);
            assert_eq!(visible.len(), 1);
            assert_eq!(visible[0].id, samples[0].id);
        }
        let other = dir.join("chapters/卷二");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("第一章 风起.md"), "另一卷").unwrap();
        let ambiguous = writing_scope(path, &request);
        assert!(writing_skill_entries(&dir, &skill, None, path, &ambiguous).is_empty());
        std::fs::write(volume.join("第一章 风起.md"), "他没有发现钥匙。").unwrap();
        assert!(writing_skill_entries(&dir, &skill, None, path, &scope).is_empty());
        let external = test_kb_entry(category, "外部技法", "保持节奏", 1.0, 99);
        write_skill_kb(&dir, category, &[external]).unwrap();
        assert_eq!(
            writing_skill_entries(&dir, "external", None, path, &scope).len(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn project_style_skill_id_is_stable() {
        let first = project_style_skill_id("C:/projects/xs/rebirth-xianyu");
        let second = project_style_skill_id("C:/projects/xs/rebirth-xianyu");
        let other = project_style_skill_id("C:/projects/xs/other");
        assert_eq!(first, second);
        assert_ne!(first, other);
        assert!(first.starts_with("project_style_"));
    }

    #[test]
    fn default_project_style_summary_has_executable_rules() {
        let summary = default_project_style_summary("测试书", None);
        assert_eq!(summary.schema_version, 3);
        assert!(!summary.style_portrait.is_empty());
        assert!(!summary.pacing_model.is_empty());
        assert!(!summary.sentence_rhythm.is_empty());
        assert!(!summary.paragraph_texture.is_empty());
        assert!(!summary.prose_do_rules.is_empty());
        assert!(!summary.banned_writing_patterns.is_empty());
        assert!(summary.overall_style.contains("测试书"));
    }

    #[test]
    fn project_style_summary_uses_initial_theme_direction() {
        let theme = serde_json::json!({
            "genre": "穿越重生·古代权谋",
            "core_conflict": "双女主在前世敌对和今世朝堂危机之间寻找新秩序。",
            "plot_outline": "第一卷重生破局，第二卷夺回朝局主动权，最终重塑朝堂规则。",
            "themes": ["信任重建", "权力代价"],
            "ending_direction": "双姝共同临朝，以制度而非私怨收束终局。",
            "protagonist_arc": "从互相猜忌到共同承担天下秩序。",
            "forbidden_moves": ["不能让前世仇恨无代价消失"]
        });

        let summary = default_project_style_summary("双姝临朝", Some(&theme));

        assert!(summary.overall_style.contains("初始化确认"));
        assert!(summary
            .suitable_genres
            .contains(&"穿越重生·古代权谋".to_string()));
        assert!(summary
            .core_characteristics
            .iter()
            .any(|item| item.contains("核心冲突") && item.contains("前世敌对")));
        assert!(summary
            .core_characteristics
            .iter()
            .any(|item| item.contains("信任重建")));
        assert!(summary
            .ending_hook_model
            .iter()
            .any(|item| item.contains("结局方向") && item.contains("共同临朝")));
        assert!(summary
            .banned_writing_patterns
            .iter()
            .any(|item| item.contains("前世仇恨")));
    }

    #[test]
    fn project_style_summary_migration_only_replaces_generic_default() {
        let generic = default_project_style_summary("双姝临朝", None);
        let mature = SkillSummary {
            overall_style: "成熟的人工风格摘要，保留独特句法。".into(),
            core_characteristics: vec!["人工确认的低饱和权谋语气。".into()],
            ..SkillSummary::default()
        };

        assert!(is_generic_project_style_summary(&generic, "双姝临朝"));
        assert!(!is_generic_project_style_summary(&mature, "双姝临朝"));
    }

    #[test]
    fn project_style_similarity_skips_near_duplicate_style() {
        let base = "她推开窗，雨声顺着檐角落下。灯影在桌案上微微一晃，她没有立刻说话，只把信纸压进袖中。\n\n门外脚步声停住时，她才抬眼看向来人，语气很轻，却像把整间屋子的风都按了下去。";
        let similar = "他推开门，雨声顺着廊下落去。灯影在墙面上微微一晃，他没有急着开口，只把铜符压进袖中。\n\n门外脚步声停住时，他才抬眼看向对方，声音很轻，却像把整条长廊的风都按了下去。";
        let entry = test_kb_entry("narrative_voice", "样本", "延续节奏", 0.92, 1);
        let mut entry = entry;
        entry.exemplary_passages = vec![ExemplaryPassage {
            text: base.into(),
            chapter: 1,
            context: "样本".into(),
            technique_notes: "样本".into(),
        }];

        let similarity = best_project_style_similarity(similar, &[entry]).unwrap();

        assert!(similarity >= 0.92, "similarity={}", similarity);
    }

    #[test]
    fn project_style_similarity_detects_style_drift() {
        let base = "她推开窗，雨声顺着檐角落下。灯影在桌案上微微一晃，她没有立刻说话，只把信纸压进袖中。\n\n门外脚步声停住时，她才抬眼看向来人，语气很轻，却像把整间屋子的风都按了下去。";
        let drift = "杀！杀！杀！众人狂吼，刀光炸开，血雨漫天！他一步踏碎石阶，怒火冲霄，连问三声：谁敢拦我？谁敢拦我？谁敢拦我？";
        let entry = test_kb_entry("narrative_voice", "样本", "延续节奏", 0.92, 1);
        let mut entry = entry;
        entry.exemplary_passages = vec![ExemplaryPassage {
            text: base.into(),
            chapter: 1,
            context: "样本".into(),
            technique_notes: "样本".into(),
        }];

        let similarity = best_project_style_similarity(drift, &[entry]).unwrap();

        assert!(similarity < 0.92, "similarity={}", similarity);
    }

    #[test]
    fn artifact_path_rejects_escape_from_skill_dir() {
        let base = std::env::temp_dir().join(format!("skill-preview-{}", Uuid::new_v4()));
        let skill_dir = base.join("skill-a");
        let outside_dir = base.join("outside");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let outside_file = outside_dir.join("secret.yaml");
        std::fs::write(&outside_file, "secret").unwrap();

        let result = validate_skill_artifact_path(&skill_dir, outside_file.to_str().unwrap());

        assert!(result.is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn artifact_file_preview_truncates_long_content() {
        let base = std::env::temp_dir().join(format!("skill-preview-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&base).unwrap();
        let artifact = base.join("stage.yaml");
        std::fs::write(&artifact, "abcdef").unwrap();

        let preview = preview_analysis_artifact_file(&artifact, 3).unwrap();

        assert_eq!(preview.kind, "file");
        assert!(preview.truncated);
        assert_eq!(preview.content.as_deref(), Some("abc"));
        let _ = std::fs::remove_dir_all(base);
    }
}
