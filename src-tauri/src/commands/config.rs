use super::common::GenericResult;
use std::path::Path;

/// 读取项目配置文件 (YAML)
#[tauri::command]
pub async fn read_config(project_path: String) -> Result<GenericResult, String> {
    let config_path = Path::new(&project_path).join("config").join("config.yaml");

    if !config_path.exists() {
        return Ok(GenericResult {
            success: false,
            data: None,
            error: Some("找不到 config/config.yaml 配置文件".to_string()),
        });
    }

    match std::fs::read_to_string(&config_path) {
        Ok(content) => Ok(GenericResult {
            success: true,
            data: Some(content),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("读取配置失败: {}", e)),
        }),
    }
}

/// 保存配置文件 (YAML 字符串直接写入)
#[tauri::command]
pub async fn save_config(project_path: String, content: String) -> Result<GenericResult, String> {
    let config_dir = Path::new(&project_path).join("config");
    // 确保 config 目录存在
    if !config_dir.exists() {
        let _ = std::fs::create_dir_all(&config_dir);
    }

    let config_path = config_dir.join("config.yaml");

    match std::fs::write(&config_path, &content) {
        Ok(_) => Ok(GenericResult {
            success: true,
            data: Some("配置保存成功".to_string()),
            error: None,
        }),
        Err(e) => Ok(GenericResult {
            success: false,
            data: None,
            error: Some(format!("写入配置失败: {}", e)),
        }),
    }
}
