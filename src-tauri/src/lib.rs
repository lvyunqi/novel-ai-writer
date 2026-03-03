// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

mod commands;
use commands::*;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            greet,
            fetch_models,
            load_project,
            read_config,
            save_config,
            list_chapters,
            read_chapter,
            save_chapter,
            chat_stream,
            refine_knowledge_from_outline,
            extract_knowledge_from_chapter,
            list_knowledge_entries,
            search_knowledge,
            add_knowledge_entry,
            update_knowledge_entry,
            delete_knowledge_entry,
            load_outline,
            save_outline,
            update_outline_node,
            create_ai_project,
            batch_update_chapter_summaries,
            batch_update_chapter_titles,
            agent_write,
            agent_chat,
            load_inspiration_sessions,
            save_inspiration_sessions,
            generate_tiered_summary,
            list_summaries,
            read_summary,
            get_writing_stats,
            sync_writing_history,
            export_project_to_txt
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
