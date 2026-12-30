mod account;
mod commands;
mod drive;
mod kashy;
mod security;
mod tasks;
mod update;
mod window;

use std::path::PathBuf;
use std::sync::Mutex;

use notenest_core::Store;
use tauri::Manager;
use tauri_plugin_window_state::StateFlags;

/// The store, or why it couldn't be opened, so the window can say so instead of the app dying silently.
pub struct Notes(pub Mutex<Result<Store, String>>);

fn open_store(app: &tauri::App) -> Result<Store, String> {
    // Lets tests run the installed app on notes of their own.
    let dir = match std::env::var_os("NOTENEST_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().app_data_dir().map_err(|e| e.to_string())?,
    };
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut store = Store::open(&dir.join("notes.db"), Box::new(security::WindowsAccount)).map_err(|e| e.to_string())?;
    store.purge_expired().map_err(|e| e.to_string())?;
    Ok(store)
}

pub fn run() {
    let context = tauri::generate_context!();
    security::set_app_id(&context.config().identifier);
    tauri::Builder::default()
        // Has to be the first plugin, so a second launch hands over before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if let Some(window) = app.get_webview_window("main") {
                // Hidden while a closed app sends its last changes.
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
            tasks::pass_on(app, &args);
        }))
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED).build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(tasks::asked_by(&std::env::args().collect::<Vec<_>>()))
        .setup(|app| {
            if let Some(main) = app.get_webview_window("main") {
                window::show(&main)?;
            }
            let store = open_store(app);
            app.manage(Notes(Mutex::new(store)));
            app.manage(account::Online::new());
            app.manage(drive::Backups::default());
            app.manage(update::Updates::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::get_note,
            commands::create_note,
            commands::save_note,
            commands::discard_note,
            commands::set_pinned,
            commands::set_priority,
            commands::set_budget,
            commands::set_color,
            commands::move_note,
            commands::set_label,
            commands::delete_note,
            commands::restore_note,
            commands::delete_forever,
            commands::empty_deleted,
            commands::purge_expired,
            commands::create_folder,
            commands::rename_folder,
            commands::delete_folder,
            commands::create_label,
            commands::rename_label,
            commands::delete_label,
            commands::set_setting,
            commands::locked_notes,
            commands::lock_note,
            commands::undo_lock,
            commands::unlock_note,
            commands::vault_status,
            commands::unlock_with_pin,
            commands::save_pin,
            commands::remove_pin,
            commands::close_vault,
            commands::unlock_with_hello,
            commands::add_hello_copy,
            account::account,
            account::sign_in,
            account::request_sync,
            account::cancel_sign_in,
            account::refresh_account,
            account::sign_out,
            account::delete_account,
            account::stop_sync,
            account::sync,
            drive::drive_access,
            drive::drive_status,
            drive::drive_task,
            drive::drive_hold_keys,
            drive::drive_check_code,
            drive::drive_adopt,
            drive::drive_auto,
            drive::copy_secret,
            drive::clear_clipboard,
            kashy::kashy_spending,
            kashy::kashy_save,
            kashy::kashy_delete,
            kashy::kashy_name_note,
            kashy::kashy_hide_locked,
            update::check_update,
            update::install_update,
            commands::open_link,
            tasks::set_new_note_task,
            tasks::take_new_note,
        ])
        .run(context)
        .expect("Notenest couldn't start");
}
