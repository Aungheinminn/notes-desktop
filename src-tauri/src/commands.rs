use notenest_core::{NewNote, Note, PinCheck, Result as StoreResult, Snapshot, Store, VaultStatus};
use serde_json::Value;
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::{security, Notes};

pub fn with<T>(notes: &Notes, f: impl FnOnce(&mut Store) -> StoreResult<T>) -> Result<T, String> {
    let mut store = notes.0.lock().map_err(|e| e.to_string())?;
    f(store.as_mut().map_err(|e| e.clone())?).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn snapshot(notes: State<'_, Notes>) -> Result<Snapshot, String> {
    with(&notes, |s| s.snapshot())
}

#[tauri::command(async)]
pub fn get_note(notes: State<'_, Notes>, id: i64) -> Result<Option<Note>, String> {
    with(&notes, |s| s.note(id))
}

#[tauri::command(async)]
pub fn create_note(notes: State<'_, Notes>, note: NewNote) -> Result<Option<Note>, String> {
    with(&notes, |s| s.create_note(&note))
}

#[tauri::command(async)]
pub fn save_note(notes: State<'_, Notes>, id: i64, body: String, doc: Option<String>, seen: Option<i64>) -> Result<Option<Note>, String> {
    with(&notes, |s| s.save_note(id, &body, doc.as_deref(), seen))
}

#[tauri::command(async)]
pub fn discard_note(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.discard_note(id))
}

#[tauri::command(async)]
pub fn set_pinned(notes: State<'_, Notes>, id: i64, pinned: bool) -> Result<(), String> {
    with(&notes, |s| s.set_pinned(id, pinned))
}

#[tauri::command(async)]
pub fn set_priority(notes: State<'_, Notes>, id: i64, priority: bool) -> Result<(), String> {
    with(&notes, |s| s.set_priority(id, priority))
}

#[tauri::command(async)]
pub fn set_budget(notes: State<'_, Notes>, id: i64, budget: i64) -> Result<(), String> {
    with(&notes, |s| s.set_budget(id, budget))
}

#[tauri::command(async)]
pub fn set_color(notes: State<'_, Notes>, id: i64, color: i64) -> Result<(), String> {
    with(&notes, |s| s.set_color(id, color))
}

#[tauri::command(async)]
pub fn move_note(notes: State<'_, Notes>, id: i64, folder_id: i64) -> Result<(), String> {
    with(&notes, |s| s.move_note(id, folder_id))
}

#[tauri::command(async)]
pub fn set_label(notes: State<'_, Notes>, id: i64, label_id: i64, on: bool) -> Result<(), String> {
    with(&notes, |s| s.set_label(id, label_id, on))
}

#[tauri::command(async)]
pub fn delete_note(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.delete_note(id))
}

#[tauri::command(async)]
pub fn restore_note(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.restore_note(id))
}

#[tauri::command(async)]
pub fn delete_forever(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.delete_forever(id))
}

#[tauri::command(async)]
pub fn empty_deleted(notes: State<'_, Notes>) -> Result<(), String> {
    with(&notes, |s| s.empty_deleted())
}

#[tauri::command(async)]
pub fn purge_expired(notes: State<'_, Notes>) -> Result<(), String> {
    with(&notes, |s| s.purge_expired())
}

#[tauri::command(async)]
pub fn create_folder(notes: State<'_, Notes>, name: String) -> Result<i64, String> {
    with(&notes, |s| s.create_folder(&name))
}

#[tauri::command(async)]
pub fn rename_folder(notes: State<'_, Notes>, id: i64, name: String) -> Result<(), String> {
    with(&notes, |s| s.rename_folder(id, &name))
}

#[tauri::command(async)]
pub fn delete_folder(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.delete_folder(id))
}

#[tauri::command(async)]
pub fn create_label(notes: State<'_, Notes>, name: String) -> Result<Option<i64>, String> {
    with(&notes, |s| s.create_label(&name))
}

#[tauri::command(async)]
pub fn rename_label(notes: State<'_, Notes>, id: i64, name: String) -> Result<(), String> {
    with(&notes, |s| s.rename_label(id, &name))
}

#[tauri::command(async)]
pub fn delete_label(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.delete_label(id))
}

#[tauri::command(async)]
pub fn set_setting(notes: State<'_, Notes>, key: String, value: Value) -> Result<(), String> {
    with(&notes, |s| s.set_setting(&key, &value))
}

#[tauri::command(async)]
pub fn locked_notes(notes: State<'_, Notes>) -> Result<Vec<Note>, String> {
    with(&notes, |s| s.locked_notes())
}

#[tauri::command(async)]
pub fn lock_note(notes: State<'_, Notes>, id: i64) -> Result<Option<Note>, String> {
    with(&notes, |s| s.lock_note(id))
}

#[tauri::command(async)]
pub fn undo_lock(notes: State<'_, Notes>, id: i64, body: String, doc: Option<String>) -> Result<(), String> {
    with(&notes, |s| s.undo_lock(id, body, doc))
}

#[tauri::command(async)]
pub fn unlock_note(notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    with(&notes, |s| s.unlock_note(id))
}

#[tauri::command(async)]
pub fn vault_status(notes: State<'_, Notes>) -> Result<VaultStatus, String> {
    with(&notes, |s| s.vault_status())
}

#[tauri::command(async)]
pub fn unlock_with_pin(notes: State<'_, Notes>, pin: String) -> Result<PinCheck, String> {
    with(&notes, |s| s.unlock_with_pin(&pin))
}

#[tauri::command(async)]
pub fn save_pin(notes: State<'_, Notes>, pin: String) -> Result<(), String> {
    with(&notes, |s| s.save_pin(&pin))
}

#[tauri::command(async)]
pub fn remove_pin(notes: State<'_, Notes>) -> Result<bool, String> {
    with(&notes, |s| s.remove_pin())
}

#[tauri::command(async)]
pub fn close_vault(notes: State<'_, Notes>) -> Result<(), String> {
    with(&notes, |s| {
        s.close_vault();
        Ok(())
    })
}

/// The store is only held before and after the prompt, so notes keep saving while Windows waits for an answer.
/// Answers "ok", "unavailable", "cancelled" or "failed".
#[tauri::command(async)]
pub fn unlock_with_hello(notes: State<'_, Notes>) -> Result<String, String> {
    let challenge = with(&notes, |s| s.device_challenge())?;
    let secret = match security::hello_secret(&challenge, false) {
        Ok(secret) => secret,
        Err(e) => return Ok(e.to_string()),
    };
    let opened = with(&notes, |s| s.unlock_with_device(&secret))?;
    Ok(if opened { "ok" } else { "failed" }.into())
}

/// Lets Windows Hello stand in for a forgotten PIN. Locked notes must be open. Answers like `unlock_with_hello`.
#[tauri::command(async)]
pub fn add_hello_copy(notes: State<'_, Notes>) -> Result<String, String> {
    let challenge = with(&notes, |s| s.device_challenge())?;
    match security::hello_secret(&challenge, true) {
        Ok(secret) => with(&notes, |s| s.add_device_copy(&secret)).map(|()| "ok".into()),
        Err(e) => Ok(e.to_string()),
    }
}

/// Note text decides what gets opened, so only web and mail addresses ever reach the shell.
#[tauri::command(async)]
pub fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if !["https://", "http://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme)) {
        return Err("not a web or mail address".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}
