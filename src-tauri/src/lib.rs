#[cfg(all(test, target_os = "windows", target_env = "msvc"))]
#[link(name = "resource", kind = "static")]
extern "C" {}

// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/
#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {}! You've been greeted from Rust!", name)
}

mod commands;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(commands::agent_runtime::AgentManager::default())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            greet,
            commands::llm::fetch_models,
            commands::llm::chat_stream,
            commands::project::load_project,
            commands::project::update_project_book_title,
            commands::project::check_app_update,
            commands::project::build_project_txt,
            commands::project::export_project_to_txt,
            commands::config::read_config,
            commands::config::save_config,
            commands::chapter::list_chapters,
            commands::chapter::read_chapter,
            commands::chapter::read_chapter_versioned,
            commands::chapter::save_chapter,
            commands::chapter::save_chapter_versioned,
            commands::agent_context::preview_chapter_context,
            commands::write_quality::check_write_quality,
            commands::write_quality::ai_review_write_quality,
            commands::state_delta::preview_state_delta,
            commands::state_delta::apply_state_delta,
            commands::state_delta::check_state_delta_sync,
            commands::state_delta::rollback_state_delta_for_chapter,
            commands::knowledge::list_knowledge_entries,
            commands::knowledge::search_knowledge,
            commands::knowledge::add_knowledge_entry,
            commands::knowledge::update_knowledge_entry,
            commands::knowledge::delete_knowledge_entry,
            commands::knowledge::refine_knowledge_from_outline,
            commands::knowledge::extract_knowledge_from_chapter,
            commands::knowledge::save_knowledge_entry,
            commands::knowledge::deduplicate_knowledge,
            commands::outline::load_outline,
            commands::outline::studio_snapshot,
            commands::outline::studio_link_manuscripts,
            commands::outline::studio_save_outline,
            commands::outline::save_outline,
            commands::outline::update_outline_node,
            commands::outline::batch_update_chapter_summaries,
            commands::outline::batch_update_chapter_titles,
            commands::ai_project::get_default_projects_dir,
            commands::ai_project::list_mobile_projects,
            commands::ai_project::export_mobile_project_backup,
            commands::ai_project::import_mobile_project_backup,
            commands::ai_project::create_ai_project,
            commands::ai_project::create_ai_project_in_default_dir,
            commands::ai_project::load_project_theme,
            commands::agent::agent_write,
            commands::agent::cancel_agent_write,
            commands::agent_runtime::get_agent_run_snapshot,
            commands::agent_runtime::get_agent_run_events,
            commands::agent_runtime::cancel_agent_run,
            commands::agent::generate_tiered_summary,
            commands::inspiration::agent_chat,
            commands::inspiration::load_inspiration_sessions,
            commands::inspiration::save_inspiration_sessions,
            commands::summaries::list_summaries,
            commands::summaries::read_summary,
            commands::stats::get_writing_stats,
            commands::stats::sync_writing_history,
            commands::character_state::list_character_states,
            commands::character_state::get_latest_character_state,
            commands::character_state::save_character_state,
            commands::character_state::batch_save_character_states,
            // Skill commands
            commands::skill::list_skills,
            commands::skill::get_skill,
            commands::skill::create_skill,
            commands::skill::update_skill,
            commands::skill::ensure_project_style_skill,
            commands::skill::append_project_style_sample,
            commands::skill::delete_skill,
            commands::skill::import_novel_to_skill,
            commands::skill::import_novel_text_to_skill,
            commands::skill::start_skill_analysis,
            commands::skill::get_analysis_progress,
            commands::skill::cancel_skill_analysis,
            commands::skill::preview_skill_analysis_artifact,
            commands::skill::list_skill_kb_entries,
            commands::skill::search_skill_kb,
            commands::skill::add_skill_kb_entry,
            commands::skill::update_skill_kb_entry,
            commands::skill::delete_skill_kb_entry,
            commands::skill::list_skill_indexes,
            commands::skill::create_skill_index,
            commands::skill::query_skill_index,
            commands::skill::preview_novel_chapters,
            commands::skill::preview_novel_text_chapters,
            commands::skill::query_model_context
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
