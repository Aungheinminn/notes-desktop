//! Expenses of a note in Kashy. The rules are in the core's `kashy.rs`; this finds the app and wakes it.

use std::path::PathBuf;

use notenest_core::{program_in, Kashy, NewPayment, Spending};
use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::commands::with;
use crate::{security, Notes};

const IDENTIFIER: &str = "com.aungheinmin.kashy";
/// Has it take in what waits in its inbox without showing itself.
const INBOX: &str = "--inbox";

/// The path, or nothing when Kashy isn't here or is too old. Looked up each time, as it can come and go.
fn program() -> Option<PathBuf> {
    // Lets tests stand in for Kashy.
    if let Some(exe) = std::env::var_os("KASHY_EXE") {
        return Some(PathBuf::from(exe)).filter(|p| p.is_file());
    }
    let (folder, version) = security::installed_app("Kashy")?;
    program_in(&folder, &version)
}

fn kashy(app: &AppHandle) -> Result<Kashy, String> {
    let folder = match std::env::var_os("KASHY_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => app.path().data_dir().map_err(|e| e.to_string())?.join(IDENTIFIER),
    };
    Ok(Kashy::new(folder))
}

/// What was written waits in the inbox when Kashy doesn't start, so that is nothing to tell the person.
fn wake() {
    if let Some(Err(e)) = program().map(|exe| security::start_unseen(&exe, INBOX)) {
        eprintln!("Kashy didn't start: {e}");
    }
}

/// None when there is no Kashy that can take expenses.
#[derive(Serialize)]
pub struct Found {
    kashy: Option<Spending>,
}

/// `id` is the note, or none for one that isn't saved yet.
#[tauri::command(async)]
pub fn kashy_spending(app: AppHandle, notes: State<'_, Notes>, id: Option<i64>) -> Result<Found, String> {
    if program().is_none() {
        return Ok(Found { kashy: None });
    }
    let uid = match id {
        Some(id) => with(&notes, |s| s.kashy_name(id))?.map(|(uid, _)| uid),
        None => None,
    };
    let spending = match uid {
        Some(uid) => kashy(&app)?.spending(&uid),
        None => kashy(&app)?.wallets().map(|wallets| Spending { wallets, payments: Vec::new() }),
    };
    Ok(Found { kashy: Some(spending.map_err(|e| e.to_string())?) })
}

#[tauri::command(async)]
pub fn kashy_save(app: AppHandle, notes: State<'_, Notes>, id: i64, payment: NewPayment) -> Result<(), String> {
    let (uid, title) = with(&notes, |s| s.kashy_name(id))?.ok_or("the note is gone")?;
    kashy(&app)?.save(&uid, &title, &payment).map_err(|e| e.to_string())?;
    wake();
    Ok(())
}

#[tauri::command(async)]
pub fn kashy_delete(app: AppHandle, uid: String) -> Result<(), String> {
    kashy(&app)?.delete(&uid).map_err(|e| e.to_string())?;
    wake();
    Ok(())
}

/// Brings the note's name on its payments up to date: its title, or nothing while it is locked. Also without Kashy,
/// whose file may still be here for when it comes back.
#[tauri::command(async)]
pub fn kashy_name_note(app: AppHandle, notes: State<'_, Notes>, id: i64) -> Result<(), String> {
    let Some((uid, title)) = with(&notes, |s| s.kashy_name(id))? else { return Ok(()) };
    if kashy(&app)?.rename_note(&uid, &title).map_err(|e| e.to_string())? {
        wake();
    }
    Ok(())
}

/// Takes the names of locked notes off their payments, in case that failed or was cut short when they were locked.
#[tauri::command(async)]
pub fn kashy_hide_locked(app: AppHandle, notes: State<'_, Notes>) -> Result<(), String> {
    let kashy = kashy(&app)?;
    let mut changed = false;
    for uid in with(&notes, |s| s.locked_uids())? {
        changed |= kashy.rename_note(&uid, "").map_err(|e| e.to_string())?;
    }
    if changed {
        wake();
    }
    Ok(())
}
