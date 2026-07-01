use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tauri::Emitter;
use uuid::Uuid;

use super::character_state::{
    batch_save_character_states, read_all_character_states, CharacterStateDetail,
    CharacterStateSnapshot,
};
use super::common::GenericResult;
use super::llm_shared::{
    build_chat_completion_body, build_http_client, emit_llm_error, normalize_chat_url,
    LlmProxyConfig, DEFAULT_LLM_MAX_TOKENS,
};
use super::outline::{load_outline, OutlineData};

/// 搜索知识库条目 (名称 / 描述部分匹配，按相关性排序)
#[tauri::command]
pub async fn search_knowledge(
    project_path: String,
    query: String,
    category: Option<String>,
) -> Result<Vec<KnowledgeEntryData>, String> {
    let entries = read_all_knowledge_entries(&project_path);
    let q = query.to_lowercase();

    let mut results: Vec<(i32, KnowledgeEntryData)> = Vec::new();

    for entry in entries {
        if let Some(ref cat) = category {
            if &entry.category != cat {
                continue;
            }
        }

        let name_lower = entry.name.to_lowercase();
        if name_lower == q {
            results.push((0, entry));
        } else if name_lower.starts_with(&q) {
            results.push((1, entry));
        } else if name_lower.contains(&q) {
            results.push((2, entry));
        } else if entry.description.to_lowercase().contains(&q) {
            results.push((3, entry));
        }
    }

    results.sort_by_key(|(p, _)| *p);
    Ok(results.into_iter().map(|(_, e)| e).collect())
}

// =====================================================================
//  知识库管理命令 (Knowledge Base CRUD)
// =====================================================================

/// 知识库条目结构 — 与 Python 的 KnowledgeEntry 对齐
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct KnowledgeEntryData {
    pub id: String,
    pub category: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub attributes: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub source_refs: Vec<serde_json::Value>,
    #[serde(default = "default_knowledge_confidence")]
    pub confidence: f32,
    #[serde(default = "default_knowledge_status")]
    pub status: String,
    #[serde(default)]
    pub first_appearance: String,
    #[serde(default)]
    pub last_updated: String,
    #[serde(default)]
    pub related_entries: Vec<String>,
}

pub fn default_knowledge_confidence() -> f32 {
    1.0
}

pub fn default_knowledge_status() -> String {
    "confirmed".to_string()
}

pub fn knowledge_source_ref(
    chapter_ref: &str,
    evidence: &str,
    confidence: f32,
    recorded_at: &str,
    visibility: &str,
) -> serde_json::Value {
    serde_json::json!({
        "chapter": chapter_ref,
        "evidence": evidence,
        "confidence": confidence,
        "recorded_at": recorded_at,
        "visibility": visibility,
    })
}

pub fn confirmed_source_ref(
    chapter_ref: &str,
    evidence: &str,
    confidence: f32,
    recorded_at: &str,
) -> serde_json::Value {
    knowledge_source_ref(chapter_ref, evidence, confidence, recorded_at, "confirmed")
}

pub fn candidate_source_ref(
    chapter_ref: &str,
    evidence: &str,
    confidence: f32,
    recorded_at: &str,
) -> serde_json::Value {
    knowledge_source_ref(chapter_ref, evidence, confidence, recorded_at, "candidate")
}

pub fn sync_governance_from_attributes(entry: &mut KnowledgeEntryData) {
    if entry.status.trim().is_empty() {
        entry.status = default_knowledge_status();
    }
    if !(0.0..=1.0).contains(&entry.confidence) || entry.confidence == 0.0 {
        entry.confidence = default_knowledge_confidence();
    }

    if entry.source_refs.is_empty() {
        if let Some(refs) = entry
            .attributes
            .get("source_refs")
            .and_then(|v| v.as_array())
        {
            entry.source_refs = refs.clone();
        } else if !entry.first_appearance.trim().is_empty() {
            entry.source_refs = vec![serde_json::json!({
                "chapter": entry.first_appearance,
                "confidence": entry.confidence,
                "visibility": entry.status,
            })];
        }
    }

    entry
        .attributes
        .entry("fact_status".to_string())
        .or_insert_with(|| serde_json::json!(entry.status.clone()));
    entry
        .attributes
        .entry("last_delta_confidence".to_string())
        .or_insert_with(|| serde_json::json!(entry.confidence));
    if !entry.source_refs.is_empty() {
        entry
            .attributes
            .entry("source_refs".to_string())
            .or_insert_with(|| serde_json::json!(entry.source_refs.clone()));
    }
    normalize_knowledge_attributes(&entry.category, &entry.name, &mut entry.attributes);
}

/// 知识库 YAML 文件顶层结构 (与 Python _save_to_disk / _load_from_disk 兼容)
#[derive(Serialize, Deserialize, Debug)]
struct KnowledgeFileWrapper {
    entries: Vec<KnowledgeEntryData>,
}

/// 从磁盘读取项目全部知识库条目
pub fn read_all_knowledge_entries(project_path: &str) -> Vec<KnowledgeEntryData> {
    let kb_dir = Path::new(project_path).join("knowledge");
    let mut all_entries = Vec::new();

    if !kb_dir.exists() {
        return all_entries;
    }

    if let Ok(dir_entries) = std::fs::read_dir(&kb_dir) {
        for entry in dir_entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map_or(false, |e| e == "yaml" || e == "yml")
            {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Ok(wrapper) = serde_yaml::from_str::<KnowledgeFileWrapper>(&content) {
                        all_entries.extend(wrapper.entries.into_iter().map(|mut entry| {
                            sync_governance_from_attributes(&mut entry);
                            entry
                        }));
                    }
                }
            }
        }
    }

    all_entries
}

/// 将条目按类别分组后写回磁盘
pub fn write_knowledge_entries(
    project_path: &str,
    entries: &[KnowledgeEntryData],
) -> Result<(), String> {
    let kb_dir = Path::new(project_path).join("knowledge");
    std::fs::create_dir_all(&kb_dir).map_err(|e| format!("创建知识库目录失败: {}", e))?;

    // 按类别分组
    let normalized_entries: Vec<KnowledgeEntryData> = entries
        .iter()
        .cloned()
        .map(|mut entry| {
            sync_governance_from_attributes(&mut entry);
            entry
        })
        .collect();
    let mut by_category: HashMap<String, Vec<&KnowledgeEntryData>> = HashMap::new();
    for entry in &normalized_entries {
        by_category
            .entry(entry.category.clone())
            .or_default()
            .push(entry);
    }

    // 清除旧的类别文件（找出磁盘上存在但分组后已空的类别）
    if let Ok(dir_entries) = std::fs::read_dir(&kb_dir) {
        for dir_entry in dir_entries.flatten() {
            let path = dir_entry.path();
            if path
                .extension()
                .map_or(false, |e| e == "yaml" || e == "yml")
            {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                // 例如 characters.yaml → category = character (去掉结尾 s)
                let cat = stem.trim_end_matches('s').to_string();
                if !by_category.contains_key(&cat) {
                    // 该类别已没有条目，写一个空列表
                    let wrapper = KnowledgeFileWrapper { entries: vec![] };
                    if let Ok(yaml_str) = serde_yaml::to_string(&wrapper) {
                        let _ = std::fs::write(&path, yaml_str);
                    }
                }
            }
        }
    }

    // 写入每个类别的 YAML 文件
    for (category, cat_entries) in &by_category {
        let filename = format!("{}s.yaml", category); // character → characters.yaml
        let file_path = kb_dir.join(&filename);
        let owned: Vec<KnowledgeEntryData> = cat_entries.iter().map(|e| (*e).clone()).collect();
        let wrapper = KnowledgeFileWrapper { entries: owned };
        let yaml_str =
            serde_yaml::to_string(&wrapper).map_err(|e| format!("序列化知识库条目失败: {}", e))?;
        std::fs::write(&file_path, yaml_str)
            .map_err(|e| format!("写入 {} 失败: {}", filename, e))?;
    }

    Ok(())
}

/// 标准化名称：去掉分隔符和空格的差异，用于模糊匹配
/// "林尘与白离" / "林尘 - 白离" / "林尘 × 白离" / "林尘 × 白离" → "林尘·白离"
fn normalize_name(name: &str) -> String {
    name.replace(" × ", "·")
        .replace(" - ", "·")
        .replace("×", "·")
        .replace("-", "·")
        .replace("与", "·")
        .replace("和", "·")
        .replace("  ", " ")
        .trim()
        .to_string()
}

/// 生成实体匹配键：去掉常见分隔符和空白，保留名字本身的语义字符。
pub fn normalize_entity_key(input: &str) -> String {
    let mut result = String::new();
    for ch in input.trim().chars() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '|' | '/'
                    | '\\'
                    | '-'
                    | '_'
                    | ':'
                    | ';'
                    | ','
                    | '.'
                    | '，'
                    | '、'
                    | '；'
                    | '。'
                    | '·'
                    | '×'
                    | '—'
                    | '–'
                    | '→'
                    | '↔'
            )
        {
            continue;
        }
        for lower in ch.to_lowercase() {
            result.push(lower);
        }
    }
    result
}

fn split_alias_text(text: &str) -> Vec<String> {
    text.split(|ch| matches!(ch, ',' | ';' | '/' | '|' | '\n' | '，' | '、' | '；' | '。'))
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn collect_string_values(value: Option<&serde_json::Value>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .filter_map(|item| item.as_str())
            .flat_map(split_alias_text)
            .collect();
    }
    value.as_str().map(split_alias_text).unwrap_or_default()
}

fn normalize_aliases(primary_name: &str, aliases: Vec<String>) -> Vec<String> {
    let primary_key = normalize_entity_key(primary_name);
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for alias in aliases {
        let alias = alias.trim();
        let alias_key = normalize_entity_key(alias);
        if alias.is_empty() || alias_key.is_empty() || alias_key == primary_key {
            continue;
        }
        if seen.insert(alias_key) {
            normalized.push(alias.to_string());
        }
    }
    normalized
}

fn collect_character_identity_keys(
    name: &str,
    attrs: &HashMap<String, serde_json::Value>,
) -> HashSet<String> {
    let mut keys = HashSet::new();
    let name_key = normalize_entity_key(name);
    if !name_key.is_empty() {
        keys.insert(name_key);
    }
    if let Some(canonical_key) = attrs
        .get("canonical_key")
        .and_then(|value| value.as_str())
        .map(normalize_entity_key)
        .filter(|key| !key.is_empty())
    {
        keys.insert(canonical_key);
    }
    for alias in collect_string_values(attrs.get("aliases"))
        .into_iter()
        .chain(collect_string_values(attrs.get("alias")))
        .chain(collect_string_values(attrs.get("nicknames")))
        .chain(collect_string_values(attrs.get("also_known_as")))
        .chain(collect_string_values(attrs.get("别名")))
    {
        let alias_key = normalize_entity_key(&alias);
        if !alias_key.is_empty() {
            keys.insert(alias_key);
        }
    }
    keys
}

fn read_attr_string(attrs: &HashMap<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| attrs.get(*key))
        .find_map(|value| {
            value
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
        })
        .map(ToOwned::to_owned)
}

fn split_relationship_name(name: &str) -> Option<(String, String)> {
    for separator in [
        "×", " X ", " x ", "->", "→", "↔", " - ", "—", "/", "与", "和",
    ] {
        if let Some((left, right)) = name.split_once(separator) {
            let left = left.trim();
            let right = right.trim();
            if !left.is_empty() && !right.is_empty() {
                return Some((left.to_string(), right.to_string()));
            }
        }
    }
    None
}

fn is_directional_relationship(rel_type: &str, attrs: &HashMap<String, serde_json::Value>) -> bool {
    if !attrs
        .get("bidirectional")
        .and_then(|value| value.as_bool())
        .unwrap_or(true)
    {
        return true;
    }
    matches!(
        normalize_entity_key(rel_type).as_str(),
        "mentor"
            | "teacher"
            | "master"
            | "disciple"
            | "parent"
            | "leader"
            | "subordinate"
            | "师徒"
            | "师父"
            | "师傅"
            | "弟子"
            | "徒弟"
            | "父子"
            | "父女"
            | "母子"
            | "母女"
            | "上下级"
            | "主从"
            | "首领"
            | "下属"
    )
}

fn relationship_key_from_parts(
    source: &str,
    target: &str,
    rel_type: &str,
    attrs: &HashMap<String, serde_json::Value>,
) -> Option<String> {
    let source_key = normalize_entity_key(source);
    let target_key = normalize_entity_key(target);
    if source_key.is_empty() || target_key.is_empty() {
        return None;
    }
    let rel_type_key = {
        let key = normalize_entity_key(rel_type);
        if key.is_empty() {
            "related".to_string()
        } else {
            key
        }
    };
    if is_directional_relationship(&rel_type_key, attrs) {
        return Some(format!(
            "relationship:directed:{}:{}",
            source_key, target_key
        ));
    }
    let (left, right) = if source_key <= target_key {
        (source_key, target_key)
    } else {
        (target_key, source_key)
    };
    Some(format!("relationship:pair:{}:{}", left, right))
}

fn relationship_key_from_attrs(
    name: &str,
    attrs: &HashMap<String, serde_json::Value>,
) -> Option<String> {
    let source = read_attr_string(
        attrs,
        &[
            "source_character",
            "source",
            "character_a",
            "from_character",
        ],
    );
    let target = read_attr_string(
        attrs,
        &["target_character", "target", "character_b", "to_character"],
    );
    let (source, target) = match (source, target) {
        (Some(source), Some(target)) => (source, target),
        _ => split_relationship_name(name)?,
    };
    let rel_type = read_attr_string(attrs, &["relationship_type", "type", "relation"])
        .unwrap_or_else(|| "related".to_string());
    relationship_key_from_parts(&source, &target, &rel_type, attrs)
}

pub fn normalize_knowledge_attributes(
    category: &str,
    name: &str,
    attrs: &mut HashMap<String, serde_json::Value>,
) {
    if category == "character" {
        let aliases = collect_string_values(attrs.get("aliases"))
            .into_iter()
            .chain(collect_string_values(attrs.get("alias")))
            .chain(collect_string_values(attrs.get("nicknames")))
            .chain(collect_string_values(attrs.get("also_known_as")))
            .chain(collect_string_values(attrs.get("别名")))
            .collect::<Vec<_>>();
        let aliases = normalize_aliases(name, aliases);
        attrs.insert("aliases".to_string(), serde_json::json!(aliases));
        attrs.insert(
            "canonical_key".to_string(),
            serde_json::json!(normalize_entity_key(name)),
        );
    }

    if category == "relationship" {
        let split_name = split_relationship_name(name);
        let source = read_attr_string(
            attrs,
            &[
                "source_character",
                "source",
                "character_a",
                "from_character",
            ],
        )
        .or_else(|| split_name.as_ref().map(|(source, _)| source.clone()));
        let target = read_attr_string(
            attrs,
            &["target_character", "target", "character_b", "to_character"],
        )
        .or_else(|| split_name.as_ref().map(|(_, target)| target.clone()));

        if let Some(source) = source {
            attrs
                .entry("source_character".to_string())
                .or_insert_with(|| serde_json::json!(source));
        }
        if let Some(target) = target {
            attrs
                .entry("target_character".to_string())
                .or_insert_with(|| serde_json::json!(target));
        }
        if let Some(source) = read_attr_string(attrs, &["source_character"]) {
            attrs.insert(
                "source_character_key".to_string(),
                serde_json::json!(normalize_entity_key(&source)),
            );
        }
        if let Some(target) = read_attr_string(attrs, &["target_character"]) {
            attrs.insert(
                "target_character_key".to_string(),
                serde_json::json!(normalize_entity_key(&target)),
            );
        }
        if let Some(key) = relationship_key_from_attrs(name, attrs) {
            attrs.insert("relationship_key".to_string(), serde_json::json!(key));
        }
    }
}

pub fn find_entry_for_upsert(
    entries: &[KnowledgeEntryData],
    name: &str,
    category: &str,
    attrs: &HashMap<String, serde_json::Value>,
) -> Option<usize> {
    if category == "relationship" {
        if let Some(key) = relationship_key_from_attrs(name, attrs) {
            return entries.iter().position(|entry| {
                entry.category == "relationship"
                    && entry
                        .attributes
                        .get("relationship_key")
                        .and_then(|value| value.as_str())
                        == Some(key.as_str())
            });
        }
        return find_entry_by_name_category(entries, name, category);
    }

    if let Some(idx) = find_entry_by_name_category(entries, name, category) {
        return Some(idx);
    }
    if category == "character" {
        let incoming_keys = collect_character_identity_keys(name, attrs);
        if !incoming_keys.is_empty() {
            let mut matches = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry.category == "character")
                .filter(|(_, entry)| {
                    let entry_keys =
                        collect_character_identity_keys(&entry.name, &entry.attributes);
                    !entry_keys.is_disjoint(&incoming_keys)
                })
                .map(|(idx, _)| idx)
                .collect::<Vec<_>>();
            matches.sort_unstable();
            matches.dedup();
            if matches.len() == 1 {
                return matches.first().copied();
            }
        }
    }
    None
}

pub fn find_entry_by_name_category(
    entries: &[KnowledgeEntryData],
    name: &str,
    category: &str,
) -> Option<usize> {
    // 先精确匹配
    if let Some(idx) = entries
        .iter()
        .position(|e| e.name == name && e.category == category)
    {
        return Some(idx);
    }
    // 再标准化后模糊匹配
    let norm = normalize_name(name);
    entries
        .iter()
        .position(|e| e.category == category && normalize_name(&e.name) == norm)
}

/// 合并 attributes：新值覆盖空值，保留已有非空值
pub fn merge_attributes(
    existing: &mut HashMap<String, serde_json::Value>,
    incoming: &HashMap<String, serde_json::Value>,
) {
    for (k, v) in incoming {
        if k == "aliases" {
            let aliases = collect_string_values(existing.get(k))
                .into_iter()
                .chain(collect_string_values(Some(v)))
                .collect::<Vec<_>>();
            let merged_aliases = normalize_aliases("", aliases);
            existing.insert(k.clone(), serde_json::json!(merged_aliases));
            continue;
        }

        let should_insert = match existing.get(k) {
            None => true,
            Some(old_v) => {
                // 已有值为 null / 空字符串 / 空对象 / 空数组 → 用新值覆盖
                old_v.is_null()
                    || old_v.as_str().map_or(false, |s| s.is_empty())
                    || old_v.as_object().map_or(false, |m| m.is_empty())
                    || old_v.as_array().map_or(false, |a| a.is_empty())
            }
        };
        if should_insert && !v.is_null() {
            existing.insert(k.clone(), v.clone());
        }
    }
}

pub fn apply_confirmed_governance(
    entry: &mut KnowledgeEntryData,
    chapter_ref: &str,
    evidence: &str,
    confidence: f32,
    recorded_at: &str,
) {
    entry.status = "confirmed".to_string();
    entry.confidence = confidence.clamp(0.0, 1.0);
    let source = confirmed_source_ref(chapter_ref, evidence, entry.confidence, recorded_at);
    entry.source_refs.push(source.clone());
    entry
        .attributes
        .insert("fact_status".to_string(), serde_json::json!("confirmed"));
    entry.attributes.insert(
        "last_delta_confidence".to_string(),
        serde_json::json!(entry.confidence),
    );
    entry.attributes.insert(
        "source_refs".to_string(),
        serde_json::json!(entry.source_refs.clone()),
    );
}

fn apply_candidate_governance(
    entry: &mut KnowledgeEntryData,
    chapter_ref: &str,
    evidence: &str,
    confidence: f32,
    recorded_at: &str,
) {
    entry.status = "candidate".to_string();
    entry.confidence = confidence.clamp(0.0, 1.0);
    let source = candidate_source_ref(chapter_ref, evidence, entry.confidence, recorded_at);
    entry.source_refs.push(source.clone());
    entry
        .attributes
        .insert("fact_status".to_string(), serde_json::json!("candidate"));
    entry.attributes.insert(
        "last_delta_confidence".to_string(),
        serde_json::json!(entry.confidence),
    );
    entry.attributes.insert(
        "source_refs".to_string(),
        serde_json::json!(entry.source_refs.clone()),
    );
}

fn new_candidate_knowledge_entry(
    category: &str,
    name: String,
    description: String,
    attributes: HashMap<String, serde_json::Value>,
    chapter_ref: &str,
    now: &str,
) -> KnowledgeEntryData {
    let mut entry = KnowledgeEntryData {
        id: Uuid::new_v4().to_string(),
        category: category.to_string(),
        name,
        description,
        attributes,
        source_refs: Vec::new(),
        confidence: 0.6,
        status: "candidate".to_string(),
        first_appearance: chapter_ref.to_string(),
        last_updated: now.to_string(),
        related_entries: vec![],
    };
    let evidence = entry.description.clone();
    apply_candidate_governance(&mut entry, chapter_ref, &evidence, 0.6, now);
    entry
}

/// 构建详细的已有知识库文本，包含 attributes 信息，帮助 AI 判断哪些条目需要补全
fn build_detailed_kb_text(entries: &[KnowledgeEntryData]) -> String {
    let mut text = String::new();
    for entry in entries {
        let attrs_info = if entry.attributes.is_empty() {
            "(属性为空)".to_string()
        } else {
            let keys: Vec<&String> = entry.attributes.keys().collect();
            format!(
                "(attrs: {})",
                keys.iter()
                    .map(|k| k.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let desc_preview: String = entry.description.chars().take(80).collect();
        text.push_str(&format!(
            "- [{}] {} : {} {}\n",
            entry.category, entry.name, desc_preview, attrs_info
        ));
    }
    text
}

/// 列出项目知识库所有条目 (可选 category 过滤)
#[tauri::command]
pub async fn list_knowledge_entries(
    project_path: String,
    category: Option<String>,
) -> Result<Vec<KnowledgeEntryData>, String> {
    let mut entries = read_all_knowledge_entries(&project_path);

    if let Some(cat) = category {
        entries.retain(|e| e.category == cat);
    }

    // 按名称排序
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(entries)
}

/// 根据大纲(按卷)精炼知识库：扫描选用的大纲卷，对比现有知识库，新增缺失项
#[tauri::command]
pub async fn refine_knowledge_from_outline(
    app: tauri::AppHandle,
    project_path: String,
    volume_ids: Vec<String>,
    endpoint: String,
    api_key: String,
    model: String,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    max_tokens: Option<u32>,
) -> Result<GenericResult, String> {
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    // 1. 获取现有大纲并提取指定卷的内容
    let outline_res = load_outline(project_path.clone()).await;
    let outline_json_str = outline_res
        .map_err(|e| format!("加载大纲失败: {}", e))?
        .data
        .unwrap_or_default();

    let outline_data: OutlineData =
        serde_json::from_str(&outline_json_str).map_err(|e| format!("解析大纲失败: {}", e))?;

    let mut selected_outline_text = String::new();
    for vol in outline_data.volumes {
        if volume_ids.contains(&vol.id) {
            selected_outline_text.push_str(&format!("【卷名】：{}\n", vol.title));
            selected_outline_text.push_str(&format!("卷简介：{}\n", vol.summary));
            for cap in vol.children {
                selected_outline_text.push_str(&format!(
                    "  - 第{}章: {} (摘要: {})\n",
                    cap.id, cap.title, cap.summary
                ));
            }
            selected_outline_text.push_str("\n");
        }
    }

    if selected_outline_text.is_empty() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到选定的卷内容".to_string()),
        });
    }

    let _ = app.emit(
        "kb-refine-progress",
        format!(
            "已加载 {} 卷大纲内容，正在分析现有知识库...",
            volume_ids.len()
        ),
    );

    // 2. 获取当前知识库内容
    let current_kb = list_knowledge_entries(project_path.clone(), None).await?;
    let existing_kb_text = build_detailed_kb_text(&current_kb);

    let categories = [
        "character",
        "faction",
        "location",
        "item",
        "relationship",
        "plot_thread",
        "timeline",
    ];
    let mut added_count = 0;
    let mut enriched_count = 0;

    // 统一定义需要 JSON 序列化的返回格式
    #[derive(Deserialize, Debug)]
    struct ExtractedEntry {
        pub name: String,
        pub description: String,
        #[serde(default)]
        pub attributes: HashMap<String, serde_json::Value>,
        #[serde(default)]
        pub first_appearance: String,
    }

    #[derive(Deserialize, Debug)]
    struct EnrichedEntry {
        pub name: String,
        #[serde(default)]
        pub description: String,
        #[serde(default)]
        pub attributes: HashMap<String, serde_json::Value>,
    }

    #[derive(Deserialize, Debug)]
    struct ExtractedEntries {
        #[serde(default)]
        new_entries: Vec<ExtractedEntry>,
        #[serde(default)]
        enriched_entries: Vec<EnrichedEntry>,
        // 兼容旧格式
        #[serde(default)]
        entries: Vec<ExtractedEntry>,
    }

    let _ = app.emit(
        "kb-refine-progress",
        format!("现有 {} 个知识库条目，开始分类精炼...", current_kb.len()),
    );

    // 分批次调用 AI 进行精炼（分角色、势力、地点、物品等），避免单次输出过长
    let total_cats = categories.len();
    for (cat_idx, &cat) in categories.iter().enumerate() {
        let cat_label = match cat {
            "character" => "角色",
            "faction" => "势力",
            "location" => "地点",
            "item" => "物品或功法",
            "relationship" => "人物关系",
            "plot_thread" => "伏笔与剧情线",
            "timeline" => "时间线事件",
            _ => cat,
        };

        let attrs_template = match cat {
            "character" => {
                r#""role": "protagonist/antagonist/supporting/minor", "gender": "性别", "age": "年龄", "appearance": {"face": "...", "build": "...", "hair": "...", "distinguishing_marks": "...", "usual_attire": "..."}, "personality": {"core_traits": ["特征"], "flaws": ["缺陷"], "fears": ["恐惧"], "desires": ["渴望"]}, "speech": {"style": "说话风格", "catchphrases": ["口头禅"], "habits": ["习惯"]}, "abilities": {"power_system": "体系", "current_level": "等级", "signature_moves": ["招式"], "limitations": ["限制"]}, "character_arc": {"arc_type": "成长/堕落/救赎", "starting_state": "...", "turning_points": ["..."], "ending_state": "..."}, "backstory": "背景故事""#
            }
            "relationship" => {
                r#""source_character": "角色A", "target_character": "角色B", "relationship_type": "friend/rival/romantic/enemy/family/mentor/alliance", "dynamics": "关系动态", "tension_points": "冲突点""#
            }
            "faction" => {
                r#""leader": "首领", "base_location": "驻地", "ideology": "理念", "goals": "目标", "members": ["重要成员"], "allies": ["盟友"], "enemies": ["敌对势力"]"#
            }
            "location" => {
                r#""terrain": "地形", "climate": "气候", "significance": "重要性", "inhabitants": "居民", "dangers": "危险因素", "notable_features": "标志性特征""#
            }
            "item" => {
                r#""item_type": "类型", "rarity": "稀有度", "abilities": "能力", "owner": "当前持有者", "origin": "来历", "limitations": "限制""#
            }
            "plot_thread" => {
                r#""thread_type": "mystery/romance/power/revenge/prophecy/secret", "priority": "main/secondary/minor", "status": "planted/active/partially_resolved/resolved", "planted_at": "埋设位置", "connected_characters": ["相关角色"]"#
            }
            "timeline" => r#""timeline_type": "main/subplot""#,
            _ => r#""#,
        };

        let prompt = format!(
            r#"你是一个小说知识库整理专家。你有两个任务：

**任务1 — 提取新条目**：从大纲中找出尚未存在于知识库中的 [{cat_label}]，生成完整信息。
**任务2 — 补全已有条目**：检查已有知识库中标注"属性为空"或属性不完整的 [{cat}] 类别条目，根据大纲中可推断的信息为它们补充详细属性。

大纲内容:
{outline}

已有知识库（含属性状况）:
{kb}

本类别推荐的 attributes 结构:
{{ {attrs_template} }}

要求：
1. 请仅处理类别为 [{cat}] 的条目
2. 新条目放入 new_entries，已有条目的补全信息放入 enriched_entries
3. enriched_entries 中只需包含你要补充的字段，无需重复已有的属性
4. attributes 请尽量按上面的模板结构填写，信息丰富详细
5. 如果大纲中没有足够信息推断某个属性，请省略该属性，不要编造

以严格 JSON 格式输出：
{{
  "new_entries": [
    {{ "name": "...", "description": "...", "attributes": {{...}}, "first_appearance": "..." }}
  ],
  "enriched_entries": [
    {{ "name": "已有条目名", "description": "更详细的描述(可选)", "attributes": {{...}} }}
  ]
}}

直接输出 JSON，不要包含任何解释文字。"#,
            cat_label = cat_label,
            cat = cat,
            outline = selected_outline_text,
            kb = existing_kb_text,
            attrs_template = attrs_template,
        );

        let _ = app.emit(
            "kb-refine-progress",
            format!(
                "({}/{}) 正在提取并补全 [{}]...",
                cat_idx + 1,
                total_cats,
                cat_label
            ),
        );

        let api_url = normalize_chat_url(&endpoint);

        let body = build_chat_completion_body(
            model.clone(),
            serde_json::json!([
                {"role": "system", "content": "你必须直接输出合法的原始 JSON 对象，禁止使用 Markdown 格式、代码围栏或 ```json 等标记包裹。"},
                {"role": "user", "content": prompt}
            ]),
            0.3,
            max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS),
            false,
            Some(serde_json::json!({ "type": "json_object" })),
        );

        let client =
            match build_http_client(Some(std::time::Duration::from_secs(120)), &proxy_config) {
                Ok(client) => client,
                Err(e) => {
                    emit_llm_error(&app, &e);
                    return Ok(GenericResult {
                        success: false,
                        data: None,
                        error: Some(e),
                    });
                }
            };

        let response = match client
            .post(&api_url)
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                emit_llm_error(&app, &format!("提取[{}]失败: {}", cat_label, e));
                continue;
            }
        };

        if response.status().is_success() {
            if let Ok(json) = response.json::<serde_json::Value>().await {
                if let Some(content) = json
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("message"))
                    .and_then(|m| m.get("content"))
                    .and_then(|c| c.as_str())
                {
                    // 过滤可能带有的 ```json ``` 前后缀
                    let clean_content = content
                        .trim()
                        .trim_start_matches("```json")
                        .trim_end_matches("```")
                        .trim();

                    if let Ok(extracted) = serde_json::from_str::<ExtractedEntries>(clean_content) {
                        let mut all_entries = read_all_knowledge_entries(&project_path);
                        let mut cat_added = 0;
                        let mut cat_enriched = 0;

                        // 合并 new_entries 和兼容旧格式的 entries
                        let mut all_new: Vec<ExtractedEntry> = extracted.new_entries;
                        all_new.extend(extracted.entries);

                        for new_entry in all_new {
                            let mut attrs = new_entry.attributes;
                            normalize_knowledge_attributes(cat, &new_entry.name, &mut attrs);
                            if let Some(idx) =
                                find_entry_for_upsert(&all_entries, &new_entry.name, cat, &attrs)
                            {
                                merge_attributes(&mut all_entries[idx].attributes, &attrs);
                                if !new_entry.description.is_empty()
                                    && new_entry.description.len()
                                        > all_entries[idx].description.len()
                                {
                                    all_entries[idx].description = new_entry.description;
                                }
                                if all_entries[idx].first_appearance.is_empty()
                                    && !new_entry.first_appearance.is_empty()
                                {
                                    all_entries[idx].first_appearance =
                                        new_entry.first_appearance.clone();
                                }
                                all_entries[idx].last_updated =
                                    Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                                sync_governance_from_attributes(&mut all_entries[idx]);
                                enriched_count += 1;
                                cat_enriched += 1;
                            } else {
                                let first_appearance = new_entry.first_appearance.clone();
                                let recorded_at =
                                    Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                                all_entries.push(new_candidate_knowledge_entry(
                                    cat,
                                    new_entry.name.clone(),
                                    new_entry.description,
                                    attrs,
                                    &first_appearance,
                                    &recorded_at,
                                ));
                                added_count += 1;
                                cat_added += 1;
                            }
                        }

                        // 处理 enriched_entries：为已有条目补全属性
                        for enriched in extracted.enriched_entries {
                            let mut attrs = enriched.attributes;
                            normalize_knowledge_attributes(cat, &enriched.name, &mut attrs);
                            if let Some(idx) =
                                find_entry_for_upsert(&all_entries, &enriched.name, cat, &attrs)
                            {
                                merge_attributes(&mut all_entries[idx].attributes, &attrs);
                                // 更新 description 如果新的更详细
                                if !enriched.description.is_empty()
                                    && enriched.description.len()
                                        > all_entries[idx].description.len()
                                {
                                    all_entries[idx].description = enriched.description;
                                }
                                all_entries[idx].last_updated =
                                    Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                                sync_governance_from_attributes(&mut all_entries[idx]);
                                enriched_count += 1;
                                cat_enriched += 1;
                            }
                        }

                        // 写回全部条目
                        let _ = write_knowledge_entries(&project_path, &all_entries);
                        let _ = app.emit(
                            "kb-refine-progress",
                            format!(
                                "({}/{}) [{}] 完成 — 新增 {}，补全 {}",
                                cat_idx + 1,
                                total_cats,
                                cat_label,
                                cat_added,
                                cat_enriched
                            ),
                        );
                    } else {
                        let _ = app.emit(
                            "kb-refine-progress",
                            format!(
                                "({}/{}) [{}] AI 输出解析失败，跳过",
                                cat_idx + 1,
                                total_cats,
                                cat_label
                            ),
                        );
                    }
                }
            }
        }
    }

    let _ = app.emit(
        "kb-refine-progress",
        format!(
            "全部完成！新增 {} 个词条，补全 {} 个已有词条",
            added_count, enriched_count
        ),
    );

    Ok(GenericResult {
        success: true,
        data: Some(format!(
            "精炼完成，新增 {} 个词条，补全 {} 个已有词条",
            added_count, enriched_count
        )),
        error: None,
    })
}

/// 新增知识库条目（upsert 语义：同名同类已存在时合并 attributes 而非新增）
#[tauri::command]
pub async fn add_knowledge_entry(
    project_path: String,
    category: String,
    name: String,
    description: String,
    attributes: Option<HashMap<String, serde_json::Value>>,
    first_appearance: Option<String>,
) -> Result<KnowledgeEntryData, String> {
    let mut entries = read_all_knowledge_entries(&project_path);
    let mut incoming_attrs = attributes.unwrap_or_default();
    normalize_knowledge_attributes(&category, &name, &mut incoming_attrs);

    if let Some(idx) = find_entry_for_upsert(&entries, &name, &category, &incoming_attrs) {
        // 合并 attributes
        merge_attributes(&mut entries[idx].attributes, &incoming_attrs);
        // 仅当旧 desc 为空或新 desc 更长时覆盖
        if entries[idx].description.is_empty() || description.len() > entries[idx].description.len()
        {
            if !description.is_empty() {
                entries[idx].description = description;
            }
        }
        entries[idx].last_updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        sync_governance_from_attributes(&mut entries[idx]);
        let result = entries[idx].clone();
        write_knowledge_entries(&project_path, &entries)?;
        Ok(result)
    } else {
        let mut new_entry = KnowledgeEntryData {
            id: Uuid::new_v4().to_string(),
            category,
            name,
            description,
            attributes: incoming_attrs,
            source_refs: Vec::new(),
            confidence: 1.0,
            status: "confirmed".to_string(),
            first_appearance: first_appearance.unwrap_or_default(),
            last_updated: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            related_entries: vec![],
        };
        sync_governance_from_attributes(&mut new_entry);
        entries.push(new_entry.clone());
        write_knowledge_entries(&project_path, &entries)?;
        Ok(new_entry)
    }
}

/// 更新知识库条目
#[tauri::command]
pub async fn update_knowledge_entry(
    project_path: String,
    entry_id: String,
    name: Option<String>,
    description: Option<String>,
    category: Option<String>,
    attributes: Option<HashMap<String, serde_json::Value>>,
) -> Result<GenericResult, String> {
    let mut entries = read_all_knowledge_entries(&project_path);

    let found = entries.iter_mut().find(|e| e.id == entry_id);
    match found {
        Some(entry) => {
            if let Some(n) = name {
                entry.name = n;
            }
            if let Some(d) = description {
                entry.description = d;
            }
            if let Some(c) = category {
                entry.category = c;
            }
            if let Some(a) = attributes {
                entry.attributes = a;
            }
            entry.last_updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
            sync_governance_from_attributes(entry);

            write_knowledge_entries(&project_path, &entries)?;

            Ok(GenericResult {
                success: true,
                data: Some("条目已更新".to_string()),
                error: None,
            })
        }
        None => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("找不到 ID 为 {} 的知识库条目", entry_id)),
        }),
    }
}

/// 提取章节知识库条目 — 使用 LLM 分析章节内容，提取/更新知识库
#[tauri::command]
pub async fn extract_knowledge_from_chapter(
    app: tauri::AppHandle,
    project_path: String,
    content: String,
    volume_title: String,
    chapter_title: String,
    endpoint: String,
    api_key: String,
    model: String,
    proxy_enabled: Option<bool>,
    proxy_url: Option<String>,
    max_tokens: Option<u32>,
) -> Result<GenericResult, String> {
    let proxy_config = LlmProxyConfig::new(proxy_enabled, proxy_url);
    if content.trim().is_empty() {
        return Ok(GenericResult {
            success: true,
            data: Some("章节内容为空，跳过提取".to_string()),
            error: None,
        });
    }

    let _ = app.emit("kb-extract-progress", "正在加载现有知识库...");

    // 1. 加载现有知识库
    let current_kb = read_all_knowledge_entries(&project_path);
    let existing_kb_text = build_detailed_kb_text(&current_kb);

    // 2. 加载现有人物状态
    let current_states = read_all_character_states(&project_path);
    let mut states_text = String::new();
    for state in &current_states {
        states_text.push_str(&format!(
            "- {} ({}): 情绪={}, 位置={}, 实力={}\n",
            state.character_name,
            state.chapter_ref,
            state.snapshot.emotional_state,
            state.snapshot.location,
            state.snapshot.power_level
        ));
    }

    let _ = app.emit("kb-extract-progress", "正在调用 AI 分析章节内容...");

    // 3. 构建提取 prompt
    let chapter_ref = format!("{} - {}", volume_title, chapter_title);
    let prompt = format!(
        r#"你是专业的小说知识库管理员。请分析以下章节内容，提取/更新以下信息：

1. **新出现的人物**：提取人物的外貌、性格、说话风格、能力等信息
2. **人物状态变化**：情绪、实力、位置、持有物品、当前目标、已知秘密等变化
3. **新的人物关系**：新建立或发生变化的关系
4. **伏笔线索**：新埋设的伏笔或已有伏笔的推进
5. **时间线事件**：本章发生的关键事件及时间节点
6. **新地点/物品**：新出现的场景或重要道具

已有知识库条目：
{existing_kb_text}

已有人物状态记录：
{states_text}

章节位置：{chapter_ref}
章节内容：
{content}

请以严格 JSON 格式输出，格式如下：
{{
  "new_characters": [
    {{
      "name": "角色名",
      "description": "简要描述",
      "attributes": {{
        "role": "protagonist/antagonist/supporting/minor",
        "gender": "性别",
        "appearance": {{ "face": "...", "build": "...", "distinguishing_marks": "..." }},
        "personality": {{ "core_traits": ["特征1"], "flaws": ["缺陷1"] }},
        "speech": {{ "style": "说话风格", "catchphrases": ["口头禅"] }},
        "abilities": {{ "power_system": "体系", "current_level": "等级" }},
        "backstory": "背景故事"
      }}
    }}
  ],
  "character_state_updates": [
    {{
      "character_name": "角色名",
      "emotional_state": "情绪状态",
      "physical_state": "身体状态",
      "power_level": "实力等级",
      "key_possessions": ["持有物品"],
      "location": "当前位置",
      "current_goals": ["当前目标"],
      "secrets_known": ["已知秘密"]
    }}
  ],
  "new_relationships": [
    {{
      "name": "角色A × 角色B",
      "description": "关系描述",
      "attributes": {{
        "source_character": "角色A",
        "target_character": "角色B",
        "relationship_type": "friend/rival/romantic/enemy/family/mentor/alliance",
        "dynamics": "关系动态"
      }}
    }}
  ],
  "plot_threads": [
    {{
      "name": "伏笔名称",
      "description": "伏笔描述",
      "is_new": true,
      "attributes": {{
        "thread_type": "mystery/romance/power/revenge/prophecy/secret",
        "priority": "main/secondary/minor",
        "status": "planted/active/partially_resolved/resolved",
        "clue_type": "plant/hint/reveal/twist/resolve",
        "clue_content": "本章中的线索内容",
        "visibility": "explicit/subtle/hidden"
      }}
    }}
  ],
  "timeline_events": [
    {{
      "time": "故事内时间",
      "event": "事件描述",
      "characters": ["相关角色"],
      "location": "地点",
      "significance": "重要性说明"
    }}
  ],
  "new_locations": [
    {{ "name": "地点名", "description": "地点描述", "attributes": {{ "terrain": "地形", "climate": "气候", "significance": "重要性", "inhabitants": "居民", "dangers": "危险因素", "notable_features": "标志性特征" }} }}
  ],
  "new_items": [
    {{ "name": "物品名", "description": "物品描述", "attributes": {{ "item_type": "类型", "rarity": "稀有度", "abilities": "能力", "owner": "当前持有者", "origin": "来历", "limitations": "限制" }} }}
  ],
  "new_factions": [
    {{ "name": "势力名", "description": "势力描述", "attributes": {{ "leader": "首领", "base_location": "驻地", "ideology": "理念", "goals": "目标", "members": ["重要成员"], "allies": ["盟友"], "enemies": ["敌对势力"] }} }}
  ]
}}

注意：
- 如果某个已有角色在本章有新信息（如首次描述了外貌、展示了能力），请在 new_characters 中输出该角色的补充信息，系统会自动合并
- 对地点、物品、关系等同理：如果已有条目在本章有新的详细信息，也请输出，系统会自动合并属性
- 如果某个类别没有新内容，返回空数组
- 人物状态变化：即使是已知角色，只要本章有状态变化就要记录
- attributes 中的字段如果章节中没有足够信息推断，可以省略，不要编造"#,
        existing_kb_text = existing_kb_text,
        states_text = if states_text.is_empty() {
            "（暂无）".to_string()
        } else {
            states_text
        },
        chapter_ref = chapter_ref,
        content = if content.len() > 50000 {
            &content[..50000]
        } else {
            &content
        },
    );

    let api_url = normalize_chat_url(&endpoint);

    let body = build_chat_completion_body(
        model,
        serde_json::json!([
            {"role": "system", "content": "你必须直接输出合法的原始 JSON 对象，禁止使用 Markdown 格式、代码围栏或 ```json 等标记包裹。"},
            {"role": "user", "content": prompt}
        ]),
        0.3,
        max_tokens.unwrap_or(DEFAULT_LLM_MAX_TOKENS),
        false,
        Some(serde_json::json!({ "type": "json_object" })),
    );

    let client = match build_http_client(Some(std::time::Duration::from_secs(180)), &proxy_config) {
        Ok(client) => client,
        Err(e) => {
            emit_llm_error(&app, &e);
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(e),
            });
        }
    };

    let response = match client
        .post(&api_url)
        .header("Authorization", format!("Bearer {}", api_key))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            emit_llm_error(&app, &format!("章节知识提取失败: {}", e));
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(format!("请求失败: {}", e)),
            });
        }
    };

    if !response.status().is_success() {
        let status = response.status();
        let body_text = response.text().await.unwrap_or_default();
        emit_llm_error(&app, &body_text);
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("API 错误 {}: {}", status, body_text)),
        });
    }

    let json = response
        .json::<serde_json::Value>()
        .await
        .map_err(|e| format!("JSON 解析失败: {}", e))?;

    let content_str = json
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("{}");

    let clean_content = content_str
        .trim()
        .trim_start_matches("```json")
        .trim_end_matches("```")
        .trim();

    let extracted: serde_json::Value = match serde_json::from_str(clean_content) {
        Ok(v) => v,
        Err(e) => {
            let _ = app.emit("kb-extract-progress", format!("解析 AI 输出失败: {}", e));
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(format!("JSON 解析失败: {}", e)),
            });
        }
    };

    let mut all_entries = read_all_knowledge_entries(&project_path);
    let mut existing_names: HashSet<String> = all_entries
        .iter()
        .map(|e| normalize_name(&e.name))
        .collect();
    let mut added_count = 0;
    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let mut merged_count = 0;

    // 4a. 处理新人物（含已有角色的属性补全）
    if let Some(chars) = extracted.get("new_characters").and_then(|v| v.as_array()) {
        for ch in chars {
            let name = ch
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }

            let desc = ch
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let mut attrs = HashMap::new();
            if let Some(attr_obj) = ch.get("attributes") {
                if let Some(map) = attr_obj.as_object() {
                    for (k, v) in map {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            normalize_knowledge_attributes("character", &name, &mut attrs);

            if let Some(idx) = find_entry_for_upsert(&all_entries, &name, "character", &attrs) {
                // 已有角色：合并属性
                merge_attributes(&mut all_entries[idx].attributes, &attrs);
                if !desc.is_empty() && desc.len() > all_entries[idx].description.len() {
                    all_entries[idx].description = desc;
                }
                all_entries[idx].last_updated = now.clone();
                sync_governance_from_attributes(&mut all_entries[idx]);
                merged_count += 1;
                let _ = app.emit("kb-extract-progress", format!("🔍 补全角色属性: {}", name));
            } else {
                all_entries.push(new_candidate_knowledge_entry(
                    "character",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
                let _ = app.emit("kb-extract-progress", format!("🔍 发现新角色: {}", name));
            }
        }
    }

    // 4b. 处理新关系（含已有关系的属性补全）
    if let Some(rels) = extracted
        .get("new_relationships")
        .and_then(|v| v.as_array())
    {
        for rel in rels {
            let name = rel
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }

            let desc = rel
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let mut attrs = HashMap::new();
            if let Some(attr_obj) = rel.get("attributes") {
                if let Some(map) = attr_obj.as_object() {
                    for (k, v) in map {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            normalize_knowledge_attributes("relationship", &name, &mut attrs);

            if let Some(idx) = find_entry_for_upsert(&all_entries, &name, "relationship", &attrs) {
                // 已有关系：合并属性
                merge_attributes(&mut all_entries[idx].attributes, &attrs);
                if !desc.is_empty() && desc.len() > all_entries[idx].description.len() {
                    all_entries[idx].description = desc;
                }
                all_entries[idx].last_updated = now.clone();
                sync_governance_from_attributes(&mut all_entries[idx]);
                merged_count += 1;
                let _ = app.emit("kb-extract-progress", format!("🔍 补全关系属性: {}", name));
            } else {
                // 添加 evolution 初始条目
                attrs.insert("evolution".to_string(), serde_json::json!([{
                    "chapter": chapter_ref,
                    "state": attrs.get("relationship_type").and_then(|v| v.as_str()).unwrap_or("unknown"),
                    "event": desc.clone()
                }]));

                all_entries.push(new_candidate_knowledge_entry(
                    "relationship",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
                let _ = app.emit("kb-extract-progress", format!("🔍 发现新关系: {}", name));
            }
        }
    }

    // 4c. 处理伏笔线索
    if let Some(threads) = extracted.get("plot_threads").and_then(|v| v.as_array()) {
        for thread in threads {
            let name = thread
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }

            let is_new = thread
                .get("is_new")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let desc = thread
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();

            if is_new && !existing_names.contains(&normalize_name(&name)) {
                let mut attrs = HashMap::new();
                if let Some(attr_obj) = thread.get("attributes") {
                    if let Some(map) = attr_obj.as_object() {
                        for (k, v) in map {
                            if k != "clue_type" && k != "clue_content" && k != "visibility" {
                                attrs.insert(k.clone(), v.clone());
                            }
                        }
                    }
                }
                // 构建 clues 数组
                let clue_type = thread
                    .get("attributes")
                    .and_then(|a| a.get("clue_type"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("plant");
                let clue_content = thread
                    .get("attributes")
                    .and_then(|a| a.get("clue_content"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let visibility = thread
                    .get("attributes")
                    .and_then(|a| a.get("visibility"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("explicit");
                attrs.insert("planted_at".to_string(), serde_json::json!(chapter_ref));
                attrs.insert(
                    "clues".to_string(),
                    serde_json::json!([{
                        "chapter": chapter_ref,
                        "type": clue_type,
                        "content": clue_content,
                        "visibility": visibility
                    }]),
                );

                all_entries.push(new_candidate_knowledge_entry(
                    "plot_thread",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
                let _ = app.emit("kb-extract-progress", format!("🔍 发现新伏笔: {}", name));
            } else {
                // 更新已有伏笔的 clues
                if let Some(existing) = all_entries
                    .iter_mut()
                    .find(|e| e.category == "plot_thread" && e.name == name)
                {
                    let clue_type = thread
                        .get("attributes")
                        .and_then(|a| a.get("clue_type"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("hint");
                    let clue_content = thread
                        .get("attributes")
                        .and_then(|a| a.get("clue_content"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let visibility = thread
                        .get("attributes")
                        .and_then(|a| a.get("visibility"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("explicit");

                    let new_clue = serde_json::json!({
                        "chapter": chapter_ref,
                        "type": clue_type,
                        "content": clue_content,
                        "visibility": visibility
                    });

                    if let Some(clues) = existing.attributes.get_mut("clues") {
                        if let Some(arr) = clues.as_array_mut() {
                            arr.push(new_clue);
                        }
                    } else {
                        existing
                            .attributes
                            .insert("clues".to_string(), serde_json::json!([new_clue]));
                    }

                    // 更新状态
                    if let Some(attr_obj) = thread.get("attributes") {
                        if let Some(status) = attr_obj.get("status").and_then(|s| s.as_str()) {
                            existing
                                .attributes
                                .insert("status".to_string(), serde_json::json!(status));
                        }
                    }
                    existing.last_updated = now.clone();
                    let _ = app.emit("kb-extract-progress", format!("🔍 更新伏笔进度: {}", name));
                }
            }
        }
    }

    // 4d. 处理时间线事件
    if let Some(events) = extracted.get("timeline_events").and_then(|v| v.as_array()) {
        if !events.is_empty() {
            // 查找或创建主线时间轴
            let timeline_name = "主线时间轴".to_string();
            let timeline_entry = all_entries
                .iter_mut()
                .find(|e| e.category == "timeline" && e.name == timeline_name);

            if let Some(existing) = timeline_entry {
                // 追加事件到已有时间轴
                if let Some(existing_events) = existing.attributes.get_mut("events") {
                    if let Some(arr) = existing_events.as_array_mut() {
                        for evt in events {
                            let mut event_obj = evt.clone();
                            if let Some(obj) = event_obj.as_object_mut() {
                                obj.insert(
                                    "chapter_ref".to_string(),
                                    serde_json::json!(chapter_ref),
                                );
                            }
                            arr.push(event_obj);
                        }
                    }
                }
                existing.last_updated = now.clone();
            } else {
                // 创建新时间轴
                let mut timeline_events = Vec::new();
                for evt in events {
                    let mut event_obj = evt.clone();
                    if let Some(obj) = event_obj.as_object_mut() {
                        obj.insert("chapter_ref".to_string(), serde_json::json!(chapter_ref));
                    }
                    timeline_events.push(event_obj);
                }

                let mut attrs = HashMap::new();
                attrs.insert("timeline_type".to_string(), serde_json::json!("main"));
                attrs.insert("events".to_string(), serde_json::json!(timeline_events));

                all_entries.push(new_candidate_knowledge_entry(
                    "timeline",
                    timeline_name,
                    "故事主线的时间推进记录".to_string(),
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                added_count += 1;
            }
            let _ = app.emit(
                "kb-extract-progress",
                format!("🔍 记录了 {} 个时间线事件", events.len()),
            );
        }
    }

    // 4e. 处理新地点（含已有地点的属性补全）
    if let Some(locs) = extracted.get("new_locations").and_then(|v| v.as_array()) {
        for loc in locs {
            let name = loc
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let desc = loc
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let mut attrs = HashMap::new();
            if let Some(attr_obj) = loc.get("attributes") {
                if let Some(map) = attr_obj.as_object() {
                    for (k, v) in map {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            if existing_names.contains(&normalize_name(&name)) {
                if let Some(idx) = find_entry_by_name_category(&all_entries, &name, "location") {
                    merge_attributes(&mut all_entries[idx].attributes, &attrs);
                    if !desc.is_empty() && desc.len() > all_entries[idx].description.len() {
                        all_entries[idx].description = desc;
                    }
                    all_entries[idx].last_updated = now.clone();
                    merged_count += 1;
                }
            } else {
                all_entries.push(new_candidate_knowledge_entry(
                    "location",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
            }
        }
    }

    // 4f. 处理新物品（含已有物品的属性补全）
    if let Some(items) = extracted.get("new_items").and_then(|v| v.as_array()) {
        for item in items {
            let name = item
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let desc = item
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let mut attrs = HashMap::new();
            if let Some(attr_obj) = item.get("attributes") {
                if let Some(map) = attr_obj.as_object() {
                    for (k, v) in map {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            if existing_names.contains(&normalize_name(&name)) {
                if let Some(idx) = find_entry_by_name_category(&all_entries, &name, "item") {
                    merge_attributes(&mut all_entries[idx].attributes, &attrs);
                    if !desc.is_empty() && desc.len() > all_entries[idx].description.len() {
                        all_entries[idx].description = desc;
                    }
                    all_entries[idx].last_updated = now.clone();
                    merged_count += 1;
                }
            } else {
                all_entries.push(new_candidate_knowledge_entry(
                    "item",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
            }
        }
    }

    // 4g. 处理新势力（含已有势力的属性补全）
    if let Some(factions) = extracted.get("new_factions").and_then(|v| v.as_array()) {
        for faction in factions {
            let name = faction
                .get("name")
                .and_then(|n| n.as_str())
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let desc = faction
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let mut attrs = HashMap::new();
            if let Some(attr_obj) = faction.get("attributes") {
                if let Some(map) = attr_obj.as_object() {
                    for (k, v) in map {
                        attrs.insert(k.clone(), v.clone());
                    }
                }
            }

            if existing_names.contains(&normalize_name(&name)) {
                if let Some(idx) = find_entry_by_name_category(&all_entries, &name, "faction") {
                    merge_attributes(&mut all_entries[idx].attributes, &attrs);
                    if !desc.is_empty() && desc.len() > all_entries[idx].description.len() {
                        all_entries[idx].description = desc;
                    }
                    all_entries[idx].last_updated = now.clone();
                    merged_count += 1;
                }
            } else {
                all_entries.push(new_candidate_knowledge_entry(
                    "faction",
                    name.clone(),
                    desc,
                    attrs,
                    &chapter_ref,
                    &now,
                ));
                existing_names.insert(normalize_name(&name));
                added_count += 1;
            }
        }
    }

    // 5. 写回知识库
    let _ = app.emit("kb-extract-progress", "正在保存知识库更新...");
    write_knowledge_entries(&project_path, &all_entries)?;

    // 6. 处理人物状态更新
    if let Some(state_updates) = extracted
        .get("character_state_updates")
        .and_then(|v| v.as_array())
    {
        if !state_updates.is_empty() {
            let mut new_states: Vec<CharacterStateSnapshot> = Vec::new();
            for su in state_updates {
                let char_name = su
                    .get("character_name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("")
                    .to_string();
                if char_name.is_empty() {
                    continue;
                }

                // 查找角色 ID
                let char_id = all_entries
                    .iter()
                    .find(|e| e.category == "character" && e.name == char_name)
                    .map(|e| e.id.clone())
                    .unwrap_or_default();

                new_states.push(CharacterStateSnapshot {
                    character_id: char_id,
                    character_name: char_name,
                    chapter_ref: chapter_ref.clone(),
                    snapshot: CharacterStateDetail {
                        emotional_state: su
                            .get("emotional_state")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        physical_state: su
                            .get("physical_state")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        power_level: su
                            .get("power_level")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        key_possessions: su
                            .get("key_possessions")
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        location: su
                            .get("location")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        current_goals: su
                            .get("current_goals")
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        secrets_known: su
                            .get("secrets_known")
                            .and_then(|v| v.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    },
                    created_at: String::new(), // batch_save will set this
                });
            }

            if !new_states.is_empty() {
                let states_json = serde_json::to_string(&new_states).unwrap_or_default();
                let _ = batch_save_character_states(project_path.clone(), states_json).await;
                let _ = app.emit(
                    "kb-extract-progress",
                    format!("🧠 更新了 {} 个角色的状态快照", new_states.len()),
                );
            }
        }
    }

    let _ = app.emit(
        "kb-extract-progress",
        format!(
            "提取完成！新增 {} 个条目，补全 {} 个已有条目",
            added_count, merged_count
        ),
    );

    Ok(GenericResult {
        success: true,
        data: Some(format!(
            "提取完成，新增 {} 个条目，补全 {} 个已有条目",
            added_count, merged_count
        )),
        error: None,
    })
}

/// 删除知识库条目
#[tauri::command]
pub async fn delete_knowledge_entry(
    project_path: String,
    entry_id: String,
) -> Result<GenericResult, String> {
    let mut entries = read_all_knowledge_entries(&project_path);
    let original_len = entries.len();

    entries.retain(|e| e.id != entry_id);

    if entries.len() < original_len {
        write_knowledge_entries(&project_path, &entries)?;
        Ok(GenericResult {
            success: true,
            data: Some("删除成功".to_string()),
            error: None,
        })
    } else {
        Ok(GenericResult {
            success: false,
            data: None,
            error: Some("未找到指定的知识库条目".to_string()),
        })
    }
}

/// 保存单条知识库记录 (新增或更新)
#[tauri::command]
pub async fn save_knowledge_entry(
    project_path: String,
    entry_json: String,
) -> Result<GenericResult, String> {
    let new_entry: KnowledgeEntryData =
        serde_json::from_str(&entry_json).map_err(|e| format!("解析知识库条目失败: {}", e))?;

    let mut entries = read_all_knowledge_entries(&project_path);
    let mut updated = false;

    // 尝试更新现有条目
    for e in &mut entries {
        if e.id == new_entry.id {
            *e = new_entry.clone();
            updated = true;
            break;
        }
    }

    // 不存在则追加
    if !updated {
        entries.push(new_entry);
    }

    write_knowledge_entries(&project_path, &entries)?;

    Ok(GenericResult {
        success: true,
        data: Some("保存知识库成功".to_string()),
        error: None,
    })
}

/// 一键清理知识库中的重复条目
/// 按 (normalized_name, category) 分组，保留 attributes 最丰富的，合并其他条目的非空字段，删除多余条目
#[tauri::command]
pub async fn deduplicate_knowledge(project_path: String) -> Result<GenericResult, String> {
    let entries = read_all_knowledge_entries(&project_path);

    // 按 (normalized_name, category) 分组，这样 "林尘与白离" / "林尘 - 白离" / "林尘 × 白离" 会归为一组
    let mut groups: HashMap<(String, String), Vec<KnowledgeEntryData>> = HashMap::new();
    for entry in entries {
        let identity_key = if entry.category == "relationship" {
            entry
                .attributes
                .get("relationship_key")
                .and_then(|value| value.as_str())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| normalize_name(&entry.name))
        } else {
            normalize_name(&entry.name)
        };
        let key = (identity_key, entry.category.clone());
        groups.entry(key).or_default().push(entry);
    }

    let mut deduplicated: Vec<KnowledgeEntryData> = Vec::new();
    let mut merged_count = 0;
    let mut removed_count = 0;
    let mut merged_names: Vec<String> = Vec::new();

    for ((_name, _category), mut group) in groups {
        if group.len() <= 1 {
            deduplicated.extend(group);
            continue;
        }

        // 按 attributes 字段数降序排列，保留最丰富的作为基底
        group.sort_by(|a, b| b.attributes.len().cmp(&a.attributes.len()));
        let mut keeper = group.remove(0);

        // 合并其余条目的字段
        for other in &group {
            merge_attributes(&mut keeper.attributes, &other.attributes);
            // description: 保留最长的
            if other.description.len() > keeper.description.len() {
                keeper.description = other.description.clone();
            }
            // first_appearance: 保留非空的
            if keeper.first_appearance.is_empty() && !other.first_appearance.is_empty() {
                keeper.first_appearance = other.first_appearance.clone();
            }
            // related_entries: 合并去重
            for rel in &other.related_entries {
                if !keeper.related_entries.contains(rel) {
                    keeper.related_entries.push(rel.clone());
                }
            }
        }

        keeper.last_updated = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        removed_count += group.len();
        merged_count += 1;
        merged_names.push(_name.clone());
        deduplicated.push(keeper);
    }

    if removed_count == 0 {
        return Ok(GenericResult {
            success: true,
            data: Some("未发现重复条目，知识库已是干净状态".to_string()),
            error: None,
        });
    }

    write_knowledge_entries(&project_path, &deduplicated)?;

    let summary = format!(
        "清理完成：合并了 {} 组重复条目，删除了 {} 个多余条目。\n合并的条目：{}",
        merged_count,
        removed_count,
        merged_names.join("、")
    );

    Ok(GenericResult {
        success: true,
        data: Some(summary),
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_entry(
        category: &str,
        name: &str,
        attributes: HashMap<String, serde_json::Value>,
    ) -> KnowledgeEntryData {
        KnowledgeEntryData {
            id: format!("{}-{}", category, name),
            category: category.to_string(),
            name: name.to_string(),
            description: String::new(),
            attributes,
            source_refs: Vec::new(),
            confidence: 1.0,
            status: "confirmed".to_string(),
            first_appearance: String::new(),
            last_updated: String::new(),
            related_entries: Vec::new(),
        }
    }

    #[test]
    fn character_aliases_are_normalized_to_canonical_alias_table() {
        let mut attrs = HashMap::new();
        attrs.insert("alias".to_string(), serde_json::json!("小林, 林照"));
        attrs.insert(
            "nicknames".to_string(),
            serde_json::json!(["守闸人", "小林"]),
        );

        normalize_knowledge_attributes("character", "林照", &mut attrs);

        let aliases = attrs
            .get("aliases")
            .and_then(|value| value.as_array())
            .expect("aliases should be written");
        assert_eq!(
            aliases,
            &vec![serde_json::json!("小林"), serde_json::json!("守闸人")]
        );
        assert_eq!(
            attrs.get("canonical_key"),
            Some(&serde_json::json!(normalize_entity_key("林照")))
        );
    }

    #[test]
    fn character_upsert_matches_unique_alias() {
        let mut existing_attrs = HashMap::new();
        existing_attrs.insert("aliases".to_string(), serde_json::json!(["守闸人"]));
        normalize_knowledge_attributes("character", "林照", &mut existing_attrs);
        let entries = vec![test_entry("character", "林照", existing_attrs)];

        let mut incoming_attrs = HashMap::new();
        normalize_knowledge_attributes("character", "守闸人", &mut incoming_attrs);

        assert_eq!(
            find_entry_for_upsert(&entries, "守闸人", "character", &incoming_attrs),
            Some(0)
        );
    }

    #[test]
    fn relationship_upsert_matches_existing_structured_key_before_name() {
        let mut existing_attrs = HashMap::new();
        existing_attrs.insert("source_character".to_string(), serde_json::json!("林照"));
        existing_attrs.insert("target_character".to_string(), serde_json::json!("白霜"));
        existing_attrs.insert("relationship_type".to_string(), serde_json::json!("friend"));
        normalize_knowledge_attributes("relationship", "林照与白霜", &mut existing_attrs);
        let entries = vec![test_entry("relationship", "林照与白霜", existing_attrs)];

        let mut incoming_attrs = HashMap::new();
        incoming_attrs.insert("source_character".to_string(), serde_json::json!("白霜"));
        incoming_attrs.insert("target_character".to_string(), serde_json::json!("林照"));
        incoming_attrs.insert("relationship_type".to_string(), serde_json::json!("friend"));
        normalize_knowledge_attributes("relationship", "白霜 × 林照", &mut incoming_attrs);

        assert_eq!(
            find_entry_for_upsert(&entries, "白霜 × 林照", "relationship", &incoming_attrs),
            Some(0)
        );
    }

    #[test]
    fn relationship_key_keeps_current_type_out_of_identity() {
        let mut existing_attrs = HashMap::new();
        existing_attrs.insert("source_character".to_string(), serde_json::json!("林照"));
        existing_attrs.insert("target_character".to_string(), serde_json::json!("白霜"));
        existing_attrs.insert("relationship_type".to_string(), serde_json::json!("rival"));
        normalize_knowledge_attributes("relationship", "林照与白霜", &mut existing_attrs);
        let entries = vec![test_entry("relationship", "林照与白霜", existing_attrs)];

        let mut incoming_attrs = HashMap::new();
        incoming_attrs.insert("source_character".to_string(), serde_json::json!("林照"));
        incoming_attrs.insert("target_character".to_string(), serde_json::json!("白霜"));
        incoming_attrs.insert(
            "relationship_type".to_string(),
            serde_json::json!("alliance"),
        );
        normalize_knowledge_attributes("relationship", "林照与白霜", &mut incoming_attrs);

        assert_eq!(
            find_entry_for_upsert(&entries, "林照与白霜", "relationship", &incoming_attrs),
            Some(0)
        );
    }
}
