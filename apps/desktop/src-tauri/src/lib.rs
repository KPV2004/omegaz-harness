mod attachments;
mod commands;
mod cowork_files;
mod cowork_review;
mod cowork_runner;
mod knowledge;
mod mod_market;
mod permissions;
mod research_cmd;
mod shell_path;
mod watcher;

use tauri::{Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // before anything else: apps opened from Finder don't get the terminal's PATH
    shell_path::inherit_shell_path();
    omegaz_core::observability::init_tracing();
    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            watcher::start(app.handle().clone());
            if let Err(err) = app.global_shortcut().on_shortcut(
                "CmdOrCtrl+Shift+Space",
                |app_handle, _shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        if let Some(window) = app_handle.get_webview_window("main") {
                            let _ = window.unminimize();
                            let _ = window.show();
                            let _ = window.set_focus();
                        }
                        if let Err(err) = app_handle.emit("omegaz://quick-ask", ()) {
                            tracing::warn!("Failed to emit omegaz://quick-ask event: {err}");
                        }
                    }
                },
            ) {
                tracing::warn!(
                    "Failed to register global shortcut CmdOrCtrl+Shift+Space (may already be in use): {err}"
                );
            }
            Ok(())
        })
        .manage(commands::StreamCancelRegistry::default())
        .manage(mod_market::PendingInstalls::default())
        .manage(permissions::PermissionBroker::default())
        .manage(cowork_runner::CoworkRunner::default())
        .invoke_handler(tauri::generate_handler![
            commands::get_app_info,
            commands::init_workspace,
            commands::list_providers,
            commands::list_mods,
            mod_market::mod_market_search,
            mod_market::mod_market_repo_mods,
            mod_market::mod_install_prepare,
            mod_market::mod_install_confirm,
            mod_market::mod_install_cancel,
            mod_market::list_managed_mods,
            mod_market::mod_set_enabled,
            mod_market::mod_set_tool_trust,
            mod_market::mod_uninstall,
            mod_market::mod_unlink,
            mod_market::mod_set_tool_ask,
            mod_market::mod_link,
            mod_market::open_external_url,
            mod_market::resolve_workspace,
            mod_market::apply_patch,
            knowledge::knowledge_overview,
            knowledge::knowledge_wiki_overview,
            knowledge::knowledge_read_doc,
            knowledge::knowledge_write_doc,
            knowledge::knowledge_pick_files,
            knowledge::knowledge_sync,
            knowledge::knowledge_add_paths,
            knowledge::knowledge_delete,
            knowledge::knowledge_pull_embed_model,
            attachments::save_attachment,
            commands::ask_llm,
            commands::ask_llm_stream,
            commands::cancel_stream,
            commands::compare_providers,
            commands::get_usage_summary,
            commands::get_provider_usage,
            commands::get_provider_quotas,
            permissions::respond_permission,
            cowork_runner::cowork_start_run,
            cowork_runner::cowork_pause_run,
            cowork_runner::cowork_stop_run,
            cowork_runner::cowork_active_runs,
            cowork_review::cowork_changes,
            cowork_review::cowork_accept_file,
            cowork_review::cowork_reject_file,
            cowork_review::cowork_finish_review,
            cowork_review::cowork_sandbox_path,
            permissions::list_permission_rules,
            permissions::remove_permission_rule,
            commands::save_learning,
            commands::suggest_learnings,
            commands::rag_search,
            commands::open_local_file,
            commands::prepare_research_prompt,
            commands::search_repo_files,
            commands::list_workspace_files,
            commands::resolve_file_mentions,
            commands::sql_check,
            commands::git_mod_status,
            commands::list_sessions,
            commands::load_session_messages,
            commands::create_session,
            commands::rename_session,
            commands::delete_session,
            commands::search_sessions,
            commands::export_session_markdown,
            commands::auto_title_session,
            commands::execute_approved_tool,
            commands::list_provider_models,
            commands::list_api_provider_status,
            commands::get_config,
            commands::save_config,
            commands::list_themes,
            commands::save_theme,
            commands::delete_theme,
            commands::set_active_theme,
            commands::set_ui_settings,
            commands::builtin_theme_ids,
            commands::reset_theme,
            cowork_files::cowork_list_dir,
            cowork_files::cowork_find_files,
            cowork_review::cowork_file_hunks,
            cowork_review::cowork_accept_hunks,
            cowork_files::cowork_read_file,
            cowork_files::cowork_file_versions,
            cowork_files::cowork_write_file,
            research_cmd::research_status,
            research_cmd::deep_research,
            research_cmd::save_research_to_knowledge,
            commands::list_cowork_tasks,
            commands::create_cowork_task,
            commands::update_cowork_plan,
            commands::steer_cowork_task,
            commands::run_cowork_step,
            commands::set_cowork_status,
            commands::delete_cowork_task,
            commands::get_current_workspace,
            commands::pick_workspace_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
