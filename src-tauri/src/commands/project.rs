use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

use super::common::GenericResult;
use super::outline::OutlineData;

const DEFAULT_UPDATE_CHANNEL_URL: &str =
    "https://cnb.cool/acmecloud/software/-/git/raw/main/zhimeng/channels/stable.json";

/// 项目加载结果
#[derive(Serialize, Deserialize, Debug)]
pub struct LoadProjectResult {
    pub success: bool,
    pub name: String,
    pub path: String,
    pub error: Option<String>,
    pub book_title: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct UpdateArtifactInfo {
    pub name: String,
    pub filename: String,
    pub os: String,
    pub arch: String,
    pub target: String,
    pub kind: String,
    pub url: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub install_hint: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub latest_tag: String,
    pub update_available: bool,
    pub channel: String,
    pub released_at: String,
    pub summary: String,
    pub changelog: Vec<String>,
    pub selected_artifact: Option<UpdateArtifactInfo>,
    pub artifacts: Vec<UpdateArtifactInfo>,
    pub manifest_url: String,
}

#[derive(Deserialize, Debug)]
struct UpdateChannelManifest {
    latest_version: String,
    latest_tag: String,
    channel: Option<String>,
    manifest_url: String,
}

#[derive(Deserialize, Debug)]
struct UpdateVersionManifest {
    version: String,
    tag: String,
    channel: Option<String>,
    released_at: Option<String>,
    summary: Option<String>,
    changelog: Option<Vec<String>>,
    artifacts: Option<Vec<UpdateArtifactInfo>>,
}

fn parse_semver_parts(value: &str) -> [u64; 3] {
    let normalized = value.trim().trim_start_matches('v');
    let core = normalized
        .split(|ch| ch == '-' || ch == '+')
        .next()
        .unwrap_or(normalized);
    let mut parts = [0_u64; 3];
    for (idx, part) in core.split('.').take(3).enumerate() {
        parts[idx] = part.parse::<u64>().unwrap_or(0);
    }
    parts
}

fn is_version_newer(latest: &str, current: &str) -> bool {
    parse_semver_parts(latest) > parse_semver_parts(current)
}

fn current_update_platform() -> (&'static str, &'static str) {
    let os = if cfg!(target_os = "android") {
        "android"
    } else if cfg!(target_os = "ios") {
        "ios"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        std::env::consts::OS
    };

    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => {
            if os == "windows" || os == "macos" {
                "x64"
            } else {
                "x86_64"
            }
        }
        "arm" => "arm",
        "x86" | "i686" => "x86",
        _ => "unknown",
    };

    (os, arch)
}

fn artifact_rank(artifact: &UpdateArtifactInfo, os: &str, arch: &str) -> i32 {
    if artifact.os != os {
        return -1;
    }

    let arch_bonus = if artifact.arch == arch {
        30
    } else if artifact.arch == "unknown" {
        5
    } else if os == "android" && arch == "arm64" && artifact.arch == "arm" {
        10
    } else {
        -20
    };

    let kind_bonus = match os {
        "android" => match artifact.kind.as_str() {
            "apk" => 100,
            "aab" => 20,
            "debug-apk" => -50,
            _ => 0,
        },
        "windows" => match artifact.kind.as_str() {
            "msi" => 100,
            "setup-exe" => 80,
            _ => 0,
        },
        "macos" => match artifact.kind.as_str() {
            "dmg" => 100,
            _ => 0,
        },
        "linux" => match artifact.kind.as_str() {
            "appimage" => 100,
            "deb" => 80,
            "rpm" => 60,
            _ => 0,
        },
        _ => 0,
    };

    kind_bonus + arch_bonus
}

fn select_update_artifact(artifacts: &[UpdateArtifactInfo]) -> Option<UpdateArtifactInfo> {
    let (os, arch) = current_update_platform();
    artifacts
        .iter()
        .cloned()
        .max_by_key(|artifact| artifact_rank(artifact, os, arch))
        .filter(|artifact| artifact_rank(artifact, os, arch) >= 0)
        .or_else(|| artifacts.first().cloned())
}

#[tauri::command]
pub async fn check_app_update(channel_url: Option<String>) -> Result<AppUpdateInfo, String> {
    let manifest_url = channel_url
        .filter(|url| !url.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_UPDATE_CHANNEL_URL.to_string());
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|err| format!("创建更新请求客户端失败: {}", err))?;

    let channel_manifest = client
        .get(&manifest_url)
        .send()
        .await
        .map_err(|err| format!("获取更新频道失败: {}", err))?
        .error_for_status()
        .map_err(|err| format!("更新频道响应异常: {}", err))?
        .json::<UpdateChannelManifest>()
        .await
        .map_err(|err| format!("解析更新频道失败: {}", err))?;

    let version_manifest = client
        .get(&channel_manifest.manifest_url)
        .send()
        .await
        .map_err(|err| format!("获取版本清单失败: {}", err))?
        .error_for_status()
        .map_err(|err| format!("版本清单响应异常: {}", err))?
        .json::<UpdateVersionManifest>()
        .await
        .map_err(|err| format!("解析版本清单失败: {}", err))?;

    let artifacts = version_manifest.artifacts.unwrap_or_default();
    let selected_artifact = select_update_artifact(&artifacts);
    let latest_version = if version_manifest.version.trim().is_empty() {
        channel_manifest.latest_version
    } else {
        version_manifest.version
    };
    let latest_tag = if version_manifest.tag.trim().is_empty() {
        channel_manifest.latest_tag
    } else {
        version_manifest.tag
    };

    Ok(AppUpdateInfo {
        current_version: current_version.clone(),
        latest_version: latest_version.clone(),
        latest_tag,
        update_available: is_version_newer(&latest_version, &current_version),
        channel: version_manifest
            .channel
            .or(channel_manifest.channel)
            .unwrap_or_else(|| "stable".to_string()),
        released_at: version_manifest.released_at.unwrap_or_default(),
        summary: version_manifest.summary.unwrap_or_default(),
        changelog: version_manifest.changelog.unwrap_or_default(),
        selected_artifact,
        artifacts,
        manifest_url: channel_manifest.manifest_url,
    })
}

fn build_project_txt_content(project_path: &str) -> Result<String, String> {
    let outline_path = Path::new(project_path).join("outline.yaml");

    // 读取大纲文件获取章节结构和书名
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
        None => return Err("未找到大纲文件(outline.yaml)，无法按照顺序导出".to_string()),
    };

    let mut full_text = String::new();
    let book_title = outline.title.clone();
    let mut author_name = String::new();

    // 尝试读取作者名（从 config.yaml）
    let config_path = Path::new(project_path).join("config").join("config.yaml");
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

    for vol in outline.volumes {
        let mut volume_text = String::new();
        let mut has_written_chapters = false;

        for cap in vol.children {
            // 读取实际文件
            let chapter_filename = format!("{}.md", cap.title.replace("/", "_").replace("\\", "_"));
            let path = Path::new(project_path)
                .join("chapters")
                .join(&vol.title)
                .join(&chapter_filename);

            if path.exists() {
                if let Ok(content) = fs::read_to_string(path) {
                    has_written_chapters = true;
                    volume_text
                        .push_str(&format!("第{}章 {}\n\n", global_chapter_index, cap.title));
                    global_chapter_index += 1;

                    // 移除文件开头可能存在的 # 标题行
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

                    volume_text.push_str(content_body.trim());
                    volume_text.push_str("\n\n");
                }
            }
        }

        // 只有当卷下有已写章节时，才添加卷标题和章节内容
        if has_written_chapters {
            full_text.push_str(&format!("【{}】\n\n", vol.title));
            full_text.push_str(&volume_text);
        }
    }

    Ok(full_text)
}

#[tauri::command]
pub async fn build_project_txt(project_path: String) -> Result<GenericResult, String> {
    match build_project_txt_content(&project_path) {
        Ok(full_text) => Ok(GenericResult {
            success: true,
            data: Some(full_text),
            error: None,
        }),
        Err(error) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(error),
        }),
    }
}

#[tauri::command]
pub async fn export_project_to_txt(
    project_path: String,
    target_file_path: String,
) -> Result<GenericResult, String> {
    let full_text = match build_project_txt_content(&project_path) {
        Ok(content) => content,
        Err(error) => {
            return Ok(GenericResult {
                success: false,
                data: None,
                error: Some(error),
            })
        }
    };

    match std::fs::write(&target_file_path, &full_text) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("导出成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("保存文件失败: {}", e)),
        }),
    }
}

/// 加载或初始化本地小说项目
#[tauri::command]
pub async fn load_project(path: String) -> Result<LoadProjectResult, String> {
    let project_path = Path::new(&path);

    // 如果路径不存在，尝试创建它
    if !project_path.exists() {
        if let Err(e) = std::fs::create_dir_all(project_path) {
            return Ok(LoadProjectResult {
                success: false,
                name: String::new(),
                path: String::new(),
                error: Some(format!("创建项目目录失败: {}", e)),
                book_title: None,
            });
        }
    } else if !project_path.is_dir() {
        return Ok(LoadProjectResult {
            success: false,
            name: String::new(),
            path: String::new(),
            error: Some("指定路径已存在但不是一个有效的目录".to_string()),
            book_title: None,
        });
    }

    // 验证或初始化核心目录结构
    let required_dirs = ["chapters", "knowledge", "config", "summaries", "reviews"];

    for dir in required_dirs {
        let dir_path = project_path.join(dir);
        if !dir_path.exists() {
            if let Err(e) = std::fs::create_dir(&dir_path) {
                return Ok(LoadProjectResult {
                    success: false,
                    name: String::new(),
                    path: String::new(),
                    error: Some(format!("初始化子目录 {} 失败: {}", dir, e)),
                    book_title: None,
                });
            }
        } else if !dir_path.is_dir() {
            return Ok(LoadProjectResult {
                success: false,
                name: String::new(),
                path: String::new(),
                error: Some(format!("路径 {} 已存在但并不是目录", dir)),
                book_title: None,
            });
        }
    }

    // 初始化默认的 config.yaml 如果不存在
    let config_file = project_path.join("config").join("config.yaml");
    if !config_file.exists() {
        let default_config = r#"
project_name: "新小说"
author: ""
version: "2.0"
LLM:
  provider: "openai"
  model: "gpt-4o"
"#;
        let _ = std::fs::write(&config_file, default_config.trim());
    }

    // 初始化 summaries.yaml 如果不存在
    let summaries_file = project_path.join("summaries").join("summaries.yaml");
    if !summaries_file.exists() {
        let default_summaries = "summaries: []\n";
        let _ = std::fs::write(&summaries_file, default_summaries);
    }

    let name = project_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();

    // 尝试从 outline.yaml 获取书名
    let mut book_title = None;
    let outline_path = project_path.join("outline.yaml");
    if outline_path.exists() {
        if let Ok(content) = std::fs::read_to_string(&outline_path) {
            if let Ok(val) = serde_yaml::from_str::<serde_json::Value>(&content) {
                if let Some(title) = val.get("title").and_then(|t| t.as_str()) {
                    book_title = Some(title.to_string());
                }
            }
        }
    }

    Ok(LoadProjectResult {
        success: true,
        name,
        path: path.clone(),
        error: None,
        book_title,
    })
}
