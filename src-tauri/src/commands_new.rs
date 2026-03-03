use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use tauri::Emitter;
use uuid::Uuid;
use chrono::Local;
use std::fs;

/// 获取可用模型列表的结果
#[derive(Serialize, Deserialize, Debug)]
pub struct FetchModelsResult {
    pub success: bool,
    pub models: Vec<String>,
    pub error: Option<String>,
}

/// 项目加载结果
#[derive(Serialize, Deserialize, Debug)]
pub struct LoadProjectResult {
    pub success: bool,
    pub name: String,
    pub path: String,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn export_project_to_txt(project_path: String, target_file_path: String) -> Result<GenericResult, String> {
    let outline_path = Path::new(&project_path).join("outline.yaml");

    // 读取大纲文件获取章节结构
    let outline_data: Option<OutlineData> = if outline_path.exists() {
        if let Ok(content) = fs::read_to_string(&outline_path) {
            serde_yaml::from_str(&content).ok()
        } else {
            None
        }
    } else {
        None
    };

    let outline = match outline_data {
        Some(data) => data,
        None => return Ok(GenericResult { success: false, data: None, error: Some("未找到大纲文件 (outline.yaml)，无法按照顺序导出".to_string()) }),
    };

    let mut full_text = String::new();

    // 从 outline.yaml 的 title 字段获取书名
    let book_title = outline.title.trim();

    // 从 config.yaml 读取作者信息
    let config_path = Path::new(&project_path).join("config").join("config.yaml");
    let mut author_name = String::new();

    if config_path.exists() {
        if let Ok(config_content) = fs::read_to_string(&config_path) {
            if let Ok(val) = serde_yaml::from_str::<serde_json::Value>(&config_content) {
                if let Some(author) = val.get("author").and_then(|a| a.as_str()) {
                    author_name = author.to_string();
                }
            }
        }
    }

    // 写入书名和作者
    full_text.push_str(&format!("《{}》\n", book_title));
    if !author_name.is_empty() {
        full_text.push_str(&format!("作者：{}\n", author_name));
    }
    full_text.push_str("\n\n");

    let mut global_chapter_index = 1;

    // 遍历所有卷，只导出有已写章节的卷
    for vol in &outline.volumes {
        let mut has_written_chapters = false;
        let mut written_chapters: Vec<(String, String)> = Vec::new();

        if let Some(children) = &vol.children {
            for cap in children {
                let chapter_filename = format!("{}.md", cap.title.replace("/", "_").replace("\\", "_"));
                let path = Path::new(&project_path)
                    .join("chapters")
                    .join(&vol.title)
                    .join(&chapter_filename);

                if path.exists() {
                    if let Ok(content) = fs::read_to_string(&path) {
                        has_written_chapters = true;
                        written_chapters.push((cap.title.clone(), content));
                    }
                }
            }
        }

        if has_written_chapters {
            full_text.push_str(&format!("【{}】\n\n", vol.title));

            for (chapter_title, content) in written_chapters {
                full_text.push_str(&format!("第{}章 {}\n\n", global_chapter_index, chapter_title));
                global_chapter_index += 1;

                let lines: Vec<&str> = content.lines().collect();
                let mut content_body = String::new();
                let mut skipped_title = false;

                for line in lines {
                    let trimmed = line.trim();
                    if !skipped_title && trimmed.starts_with('#') {
                        skipped_title = true;
                        continue;
                    }
                    if skipped_title && content_body.is_empty() && trimmed.is_empty() {
                        continue;
                    }
                    content_body.push_str(line);
                    content_body.push('\n');
                }

                full_text.push_str(content_body.trim());
                full_text.push_str("\n\n");
            }
        }
    }

    match std::fs::write(&target_file_path, &full_text) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("导出成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("保存文件失败：{}", e)),
        }),
    }
}
