use std::collections::HashMap;
use std::path::{Path, PathBuf};
use uuid::Uuid;

use super::common::GenericResult;
use super::knowledge::{
    find_entry_for_upsert, merge_attributes, normalize_knowledge_attributes,
    read_all_knowledge_entries, write_knowledge_entries, KnowledgeEntryData,
};
use super::outline::{OutlineData, OutlineNodeData};
use super::project::load_project;
use tauri::Manager;

fn get_default_projects_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("无法获取 app data 目录: {}", e))?;
    Ok(data_dir.join("projects"))
}

fn ensure_default_projects_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let root = get_default_projects_root(app)?;
    std::fs::create_dir_all(&root).map_err(|e| format!("创建默认项目库失败: {}", e))?;
    Ok(root)
}

fn sanitize_project_folder_name(folder_name: &str) -> String {
    let mut output = String::new();
    let mut last_was_dash = false;

    for ch in folder_name.trim().chars() {
        let safe = ch.is_alphanumeric() || matches!(ch, '-' | '_');
        if safe {
            output.push(ch);
            last_was_dash = false;
        } else if !last_was_dash {
            output.push('-');
            last_was_dash = true;
        }

        if output.chars().count() >= 64 {
            break;
        }
    }

    let cleaned = output
        .trim_matches(|ch| matches!(ch, '-' | '_' | '.'))
        .to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "novel".to_string()
    } else {
        cleaned
    }
}

fn allocate_project_dir(root: &Path, folder_name: &str) -> Result<PathBuf, String> {
    let safe_name = sanitize_project_folder_name(folder_name);
    for index in 0..1000 {
        let candidate_name = if index == 0 {
            safe_name.clone()
        } else {
            format!("{}-{}", safe_name, index + 1)
        };
        let candidate = root.join(candidate_name);
        if !candidate.exists() {
            return Ok(candidate);
        }
    }

    Err("无法为新项目分配可用目录名".to_string())
}

fn read_mobile_project_entry(project_dir: &Path) -> Option<serde_json::Value> {
    if !project_dir.is_dir() {
        return None;
    }

    let name = project_dir.file_name()?.to_string_lossy().to_string();
    let outline_path = project_dir.join("outline.yaml");
    let mut title = name.clone();
    let mut volume_count = 0usize;
    let mut chapter_count = 0usize;

    if outline_path.exists() {
        if let Ok(content) = std::fs::read_to_string(&outline_path) {
            if let Ok(outline) = serde_yaml::from_str::<OutlineData>(&content) {
                title = outline.title;
                volume_count = outline.volumes.len();
                chapter_count = outline.volumes.iter().map(|vol| vol.children.len()).sum();
            }
        }
    }

    let modified_at = project_dir
        .metadata()
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or_default();

    Some(serde_json::json!({
        "name": name,
        "title": title,
        "path": project_dir.to_string_lossy().to_string(),
        "volume_count": volume_count,
        "chapter_count": chapter_count,
        "modified_at": modified_at,
    }))
}

/// 获取应用内部默认项目库目录。移动端使用这个目录替代手动选择文件夹。
#[tauri::command]
pub async fn get_default_projects_dir(app: tauri::AppHandle) -> Result<GenericResult, String> {
    let root = ensure_default_projects_root(&app)?;
    Ok(GenericResult {
        success: true,
        data: Some(root.to_string_lossy().to_string()),
        error: None,
    })
}

/// 列出应用内部项目库。主要供 Android / iOS 项目管理页使用。
#[tauri::command]
pub async fn list_mobile_projects(app: tauri::AppHandle) -> Result<GenericResult, String> {
    let root = ensure_default_projects_root(&app)?;
    let mut projects = Vec::new();

    let entries = std::fs::read_dir(&root).map_err(|e| format!("读取默认项目库失败: {}", e))?;
    for entry in entries.flatten() {
        if let Some(project) = read_mobile_project_entry(&entry.path()) {
            projects.push(project);
        }
    }

    projects.sort_by(|a, b| {
        b.get("modified_at")
            .and_then(|value| value.as_u64())
            .cmp(&a.get("modified_at").and_then(|value| value.as_u64()))
    });

    Ok(GenericResult {
        success: true,
        data: Some(serde_json::to_string(&projects).unwrap_or_else(|_| "[]".to_string())),
        error: None,
    })
}

/// 在应用内部默认项目库创建 AI 项目，避免移动端暴露本地路径选择。
#[tauri::command]
pub async fn create_ai_project_in_default_dir(
    app: tauri::AppHandle,
    folder_name: String,
    theme_json: String,
) -> Result<GenericResult, String> {
    let root = ensure_default_projects_root(&app)?;
    let project_dir = allocate_project_dir(&root, &folder_name)?;
    let project_path = project_dir.to_string_lossy().to_string();

    let create_result = create_ai_project(project_path.clone(), theme_json).await?;
    if !create_result.success {
        return Ok(create_result);
    }

    Ok(GenericResult {
        success: true,
        data: Some(
            serde_json::json!({
                "message": "项目生成成功",
                "path": project_path,
                "name": project_dir
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| "novel".to_string())
            })
            .to_string(),
        ),
        error: None,
    })
}

fn json_str(value: &serde_json::Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|v| v.as_str()) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn json_str_array(value: &serde_json::Value, keys: &[&str]) -> Vec<String> {
    for key in keys {
        if let Some(arr) = value.get(*key).and_then(|v| v.as_array()) {
            let items: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
        if let Some(text) = value.get(*key).and_then(|v| v.as_str()) {
            let items: Vec<String> = text
                .split(|ch| matches!(ch, ',' | '，' | '、' | '\n'))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !items.is_empty() {
                return items;
            }
        }
    }
    Vec::new()
}

fn push_field(lines: &mut Vec<String>, label: &str, value: String) {
    if !value.trim().is_empty() {
        lines.push(format!("{}：{}", label, value.trim()));
    }
}

fn push_array_field(lines: &mut Vec<String>, label: &str, values: Vec<String>) {
    if !values.is_empty() {
        lines.push(format!("{}：{}", label, values.join("；")));
    }
}

fn build_volume_custom_requirements(
    vol: &serde_json::Value,
    theme: &serde_json::Value,
    volume_index: usize,
) -> String {
    let mut lines = vec![format!("初始化卷序：第{}卷", volume_index)];
    push_field(
        &mut lines,
        "本卷职责",
        json_str(
            vol,
            &["role", "volume_role", "volumeRole", "叙事职责", "本卷职责"],
        ),
    );
    push_field(
        &mut lines,
        "开局状态",
        json_str(vol, &["opening_state", "openingState", "开局状态"]),
    );
    push_field(
        &mut lines,
        "中段转折",
        json_str(
            vol,
            &["turning_point", "turningPoint", "中段转折", "核心转折"],
        ),
    );
    push_field(
        &mut lines,
        "高潮事件",
        json_str(vol, &["climax", "高潮事件"]),
    );
    push_field(
        &mut lines,
        "卷尾交接",
        json_str(
            vol,
            &[
                "ending_handoff",
                "endingHandoff",
                "handoff",
                "卷尾交接",
                "结尾交接",
            ],
        ),
    );
    push_field(
        &mut lines,
        "人物弧线",
        json_str(
            vol,
            &["character_arc", "characterArc", "角色弧线", "人物弧线"],
        ),
    );
    push_array_field(
        &mut lines,
        "本卷禁写",
        json_str_array(
            vol,
            &[
                "forbidden_moves",
                "forbiddenMoves",
                "constraints",
                "禁写事项",
                "约束",
            ],
        ),
    );
    push_array_field(
        &mut lines,
        "全书禁写",
        json_str_array(
            theme,
            &[
                "forbidden_moves",
                "forbiddenMoves",
                "constraints",
                "禁写事项",
                "不能写",
            ],
        ),
    );
    lines.join("\n")
}

fn build_chapter_custom_requirements(ch: &serde_json::Value) -> String {
    let mut lines = vec!["初始化锚点：true".to_string()];
    push_field(
        &mut lines,
        "章节功能",
        json_str(
            ch,
            &[
                "scene_function",
                "sceneFunction",
                "chapter_role",
                "chapterRole",
                "章节功能",
                "场景功能",
            ],
        ),
    );
    push_field(
        &mut lines,
        "章尾钩子",
        json_str(
            ch,
            &["ending_hook", "endingHook", "hook", "章尾钩子", "结尾钩子"],
        ),
    );
    push_field(
        &mut lines,
        "连续性说明",
        json_str(
            ch,
            &[
                "continuity_note",
                "continuityNote",
                "continuity",
                "衔接说明",
                "连续性说明",
            ],
        ),
    );
    push_array_field(
        &mut lines,
        "本章禁写",
        json_str_array(
            ch,
            &[
                "forbidden_moves",
                "forbiddenMoves",
                "constraints",
                "禁写事项",
                "约束",
            ],
        ),
    );
    lines.join("\n")
}

fn build_gap_chapter_requirements(
    vol: &serde_json::Value,
    theme: &serde_json::Value,
    chapter_index: i32,
) -> String {
    let mut lines = vec![
        "outline_gap：true".to_string(),
        format!(
            "补全目标：第{}章需要按本卷职责、前后章节锚点和全书主线连续生成。",
            chapter_index
        ),
        "连续性要求：不得跳过上一章因果，不得提前解决本卷高潮，不得改写已确认设定。".to_string(),
    ];
    push_field(
        &mut lines,
        "本卷职责",
        json_str(
            vol,
            &["role", "volume_role", "volumeRole", "叙事职责", "本卷职责"],
        ),
    );
    push_field(
        &mut lines,
        "卷尾交接",
        json_str(
            vol,
            &[
                "ending_handoff",
                "endingHandoff",
                "handoff",
                "卷尾交接",
                "结尾交接",
            ],
        ),
    );
    push_array_field(
        &mut lines,
        "禁写事项",
        [
            json_str_array(
                theme,
                &[
                    "forbidden_moves",
                    "forbiddenMoves",
                    "constraints",
                    "禁写事项",
                    "不能写",
                ],
            ),
            json_str_array(
                vol,
                &[
                    "forbidden_moves",
                    "forbiddenMoves",
                    "constraints",
                    "禁写事项",
                    "约束",
                ],
            ),
        ]
        .concat(),
    );
    lines.join("\n")
}

/// 读取 AI 初始化时保存的项目圣经，供前端大纲生成链路组装全局上下文。
#[tauri::command]
pub async fn load_project_theme(project_path: String) -> Result<GenericResult, String> {
    let theme_path = Path::new(&project_path).join("config").join("theme.yaml");
    if !theme_path.exists() {
        return Ok(GenericResult {
            success: true,
            data: Some("null".to_string()),
            error: None,
        });
    }

    match std::fs::read_to_string(&theme_path) {
        Ok(content) => match serde_yaml::from_str::<serde_json::Value>(&content) {
            Ok(value) => Ok(GenericResult {
                success: true,
                data: Some(serde_json::to_string(&value).unwrap_or_default()),
                error: None,
            }),
            Err(e) => Ok(GenericResult {
                success: false,
                data: None,
                error: Some(format!("theme.yaml 解析失败: {}", e)),
            }),
        },
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("读取 theme.yaml 失败: {}", e)),
        }),
    }
}

/// 创建 AI 辅助生成的项目
#[tauri::command]
pub async fn create_ai_project(
    project_path: String,
    theme_json: String,
) -> Result<GenericResult, String> {
    // 1. 初始化空项目目录
    let load_res = load_project(project_path.clone()).await?;
    if !load_res.success {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("项目目录初始化失败: {:?}", load_res.error)),
        });
    }

    let project_dir = Path::new(&project_path);
    let theme_value: serde_json::Value =
        serde_json::from_str(&theme_json).map_err(|e| format!("解析题材 JSON 失败: {}", e))?;

    // 2. 保存 config/theme.yaml
    let theme_yaml_str = serde_yaml::to_string(&theme_value)
        .map_err(|e| format!("序列化 theme.yaml 失败: {}", e))?;
    let theme_path = project_dir.join("config").join("theme.yaml");
    std::fs::write(&theme_path, &theme_yaml_str)
        .map_err(|e| format!("写入 theme.yaml 失败: {}", e))?;

    // 3. 构建大纲并保存 outline.yaml
    // 从 theme 提取 volumes，并加上默认的 title 和 total_target_chapters
    let mut outline_volumes = Vec::new();
    let mut global_chapter_index = 1;
    if let Some(volumes_arr) = theme_value.get("volumes").and_then(|v| v.as_array()) {
        for vol in volumes_arr {
            // 构造 OutlineNodeData
            let vol_title = vol
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("新建卷")
                .to_string();
            let vol_summary = vol
                .get("summary")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let vol_chapters = vol
                .get("chapter_count")
                .and_then(|c| c.as_i64())
                .unwrap_or(20) as i32;
            let vol_custom_requirements =
                build_volume_custom_requirements(vol, &theme_value, outline_volumes.len() + 1);

            let mut children = Vec::new();
            let mut current_vol_chapters_added = 0;

            // 首先尝试读取 AI 生成的具体章节
            if let Some(chapters_arr) = vol.get("chapters").and_then(|c| c.as_array()) {
                for ch in chapters_arr {
                    let ch_title = ch
                        .get("title")
                        .and_then(|t| t.as_str())
                        .unwrap_or(&format!("第{}章", global_chapter_index))
                        .to_string();
                    let ch_summary = ch
                        .get("summary")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();

                    let key_events = ch
                        .get("key_events")
                        .and_then(|k| k.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();

                    let characters_involved = ch
                        .get("characters_involved")
                        .and_then(|k| k.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(String::from))
                                .collect()
                        })
                        .unwrap_or_default();

                    children.push(OutlineNodeData {
                        id: Uuid::new_v4().to_string(),
                        level: 2,
                        title: ch_title,
                        summary: ch_summary,
                        status: "not_started".to_string(),
                        key_events,
                        characters_involved,
                        custom_requirements: build_chapter_custom_requirements(ch),
                        children: vec![],
                    });
                    global_chapter_index += 1;
                    current_vol_chapters_added += 1;
                }
            }

            // 然后把该卷剩下的所需章节全部用空白章节补齐
            while current_vol_chapters_added < vol_chapters {
                children.push(OutlineNodeData {
                    id: Uuid::new_v4().to_string(),
                    level: 2,
                    title: format!("第{}章", global_chapter_index),
                    summary: "".to_string(),
                    status: "not_started".to_string(),
                    key_events: vec![],
                    characters_involved: vec![],
                    custom_requirements: build_gap_chapter_requirements(
                        vol,
                        &theme_value,
                        global_chapter_index,
                    ),
                    children: vec![],
                });
                global_chapter_index += 1;
                current_vol_chapters_added += 1;
            }

            let node = OutlineNodeData {
                id: Uuid::new_v4().to_string(),
                level: 1,
                title: vol_title,
                summary: vol_summary,
                status: "not_started".to_string(),
                key_events: vec![],
                characters_involved: vec![],
                custom_requirements: vol_custom_requirements,
                children,
            };
            outline_volumes.push(node);
        }
    }

    let novel_title = theme_value
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("AI 生成小说")
        .to_string();
    let target_chapters = theme_value
        .get("target_chapters")
        .and_then(|n| n.as_i64())
        .unwrap_or(100) as i32;

    let outline_data = OutlineData {
        title: novel_title.clone(),
        total_target_chapters: target_chapters,
        volumes: outline_volumes,
    };

    let outline_yaml_str =
        serde_yaml::to_string(&outline_data).map_err(|e| format!("大纲序列化失败: {}", e))?;
    let outline_path = project_dir.join("outline.yaml");
    std::fs::write(&outline_path, &outline_yaml_str)
        .map_err(|e| format!("写入 outline.yaml 失败: {}", e))?;

    // 4. 将提前生成的各大设定块写入知识库
    let mut kb_entries = read_all_knowledge_entries(&project_path);

    let categories = vec![
        ("main_characters", "character"),
        ("main_relationships", "relationship"),
        ("main_factions", "faction"),
        ("system_rules", "system_rule"),
        ("key_locations", "location"),
        ("important_items", "item"),
        ("historical_events", "event"),
        ("worldview_elements", "world"),
    ];

    for (json_key, category) in categories {
        if let Some(arr) = theme_value.get(json_key).and_then(|c| c.as_array()) {
            for val in arr {
                let name = val
                    .get("name")
                    .and_then(|n| n.as_str())
                    .unwrap_or("未命名")
                    .to_string();
                let desc = val
                    .get("description")
                    .and_then(|d| d.as_str())
                    .unwrap_or("")
                    .to_string();

                let mut attrs = HashMap::new();
                if category == "character" {
                    let role = val
                        .get("role")
                        .and_then(|r| r.as_str())
                        .unwrap_or("supporting")
                        .to_string();
                    let motivation = val
                        .get("motivation")
                        .and_then(|m| m.as_str())
                        .unwrap_or("")
                        .to_string();
                    let gender = val
                        .get("gender")
                        .and_then(|g| g.as_str())
                        .unwrap_or("")
                        .to_string();
                    let age = val
                        .get("age")
                        .and_then(|a| a.as_str())
                        .unwrap_or("")
                        .to_string();

                    attrs.insert("role".to_string(), serde_json::json!(role));
                    if !gender.is_empty() {
                        attrs.insert("gender".to_string(), serde_json::json!(gender));
                    }
                    if !age.is_empty() {
                        attrs.insert("age".to_string(), serde_json::json!(age));
                    }

                    // 结构化外貌
                    let mut appearance = serde_json::Map::new();
                    if let Some(face) = val.get("face").and_then(|f| f.as_str()) {
                        appearance.insert("face".to_string(), serde_json::json!(face));
                    }
                    if let Some(build) = val.get("build").and_then(|b| b.as_str()) {
                        appearance.insert("build".to_string(), serde_json::json!(build));
                    }
                    if !appearance.is_empty() {
                        attrs.insert(
                            "appearance".to_string(),
                            serde_json::Value::Object(appearance),
                        );
                    }

                    // 结构化性格
                    let mut personality = serde_json::Map::new();
                    if let Some(traits) = val.get("personality_traits").and_then(|p| p.as_array()) {
                        personality.insert("core_traits".to_string(), serde_json::json!(traits));
                    }
                    if let Some(flaws) = val.get("flaws").and_then(|f| f.as_array()) {
                        personality.insert("flaws".to_string(), serde_json::json!(flaws));
                    }
                    if !personality.is_empty() {
                        attrs.insert(
                            "personality".to_string(),
                            serde_json::Value::Object(personality),
                        );
                    }

                    // 说话风格
                    if let Some(speech_style) = val.get("speech_style").and_then(|s| s.as_str()) {
                        attrs.insert(
                            "speech".to_string(),
                            serde_json::json!({ "style": speech_style }),
                        );
                    }

                    // 能力设定
                    let mut abilities = serde_json::Map::new();
                    if let Some(power) = val.get("power_system").and_then(|p| p.as_str()) {
                        abilities.insert("power_system".to_string(), serde_json::json!(power));
                    }
                    if let Some(level) = val.get("current_level").and_then(|l| l.as_str()) {
                        attrs.insert("power_level".to_string(), serde_json::json!(level));
                    }
                    if !abilities.is_empty() {
                        attrs.insert(
                            "abilities".to_string(),
                            serde_json::Value::Object(abilities),
                        );
                    }

                    // 弧光
                    if let Some(arc_type) = val.get("arc_type").and_then(|a| a.as_str()) {
                        attrs.insert(
                            "character_arc".to_string(),
                            serde_json::json!({ "arc_type": arc_type }),
                        );
                    }

                    if !motivation.is_empty() {
                        attrs.insert("backstory".to_string(), serde_json::json!(motivation));
                    }
                } else if category == "relationship" {
                    // 关系类别结构化
                    if let Some(src) = val.get("source_character").and_then(|s| s.as_str()) {
                        attrs.insert("source_character".to_string(), serde_json::json!(src));
                    }
                    if let Some(tgt) = val.get("target_character").and_then(|t| t.as_str()) {
                        attrs.insert("target_character".to_string(), serde_json::json!(tgt));
                    }
                    if let Some(rel_type) = val.get("relationship_type").and_then(|r| r.as_str()) {
                        attrs.insert("relationship_type".to_string(), serde_json::json!(rel_type));
                    }
                    if let Some(dynamics) = val.get("dynamics").and_then(|d| d.as_str()) {
                        attrs.insert("dynamics".to_string(), serde_json::json!(dynamics));
                    }
                }

                normalize_knowledge_attributes(category, &name, &mut attrs);

                if let Some(idx) = find_entry_for_upsert(&kb_entries, &name, category, &attrs) {
                    // 同名同类已存在：合并 attributes
                    merge_attributes(&mut kb_entries[idx].attributes, &attrs);
                    if kb_entries[idx].description.is_empty()
                        || desc.len() > kb_entries[idx].description.len()
                    {
                        if !desc.is_empty() {
                            kb_entries[idx].description = desc;
                        }
                    }
                    kb_entries[idx].last_updated =
                        chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
                } else {
                    let new_entry = KnowledgeEntryData {
                        id: Uuid::new_v4().to_string(),
                        category: category.to_string(),
                        name,
                        description: desc,
                        attributes: attrs,
                        source_refs: Vec::new(),
                        confidence: 1.0,
                        status: "confirmed".to_string(),
                        first_appearance: "".to_string(),
                        last_updated: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                        related_entries: vec![],
                    };
                    kb_entries.push(new_entry);
                }
            }
        }
    }

    let _ = write_knowledge_entries(&project_path, &kb_entries);

    Ok(GenericResult {
        success: true,
        data: Some("项目生成成功".to_string()),
        error: None,
    })
}
