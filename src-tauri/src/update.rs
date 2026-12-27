use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use url::Url;

/// For the download too, so a slow connection still gets through.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The update found by the last check, waiting for the person to say yes.
#[derive(Default)]
pub struct Updates(Mutex<Option<Update>>);

#[derive(Serialize)]
pub struct Available {
    version: String,
}

/// A stand-in for the release page, for tests. Only one on this very PC is ever accepted, and an update still has to
/// be signed with Notenest's key.
fn test_endpoint() -> Option<Url> {
    std::env::var("NOTENEST_TEST_UPDATES").ok().filter(|url| url.starts_with("https://localhost:")).and_then(|url| url.parse().ok())
}

#[tauri::command]
pub async fn check_update(app: AppHandle, updates: State<'_, Updates>) -> Result<Option<Available>, String> {
    let mut builder = app.updater_builder().timeout(TIMEOUT);
    if let Some(url) = test_endpoint() {
        builder = builder.endpoints(vec![url]).map_err(|e| e.to_string())?;
    }
    let found = builder.build().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    let available = found.as_ref().map(|u| Available { version: u.version.clone() });
    *updates.0.lock().unwrap_or_else(PoisonError::into_inner) = found;
    Ok(available)
}

/// Downloads the update and hands over to its installer, which closes the app and opens the new version. Only
/// returns when something went wrong.
#[tauri::command]
pub async fn install_update(app: AppHandle, updates: State<'_, Updates>) -> Result<(), String> {
    let update = updates.0.lock().unwrap_or_else(PoisonError::into_inner).clone().ok_or("no update was found")?;
    let mut done = 0;
    let mut shown = 0;
    let progress = |chunk: usize, total: Option<u64>| {
        done += chunk as u64;
        let percent = total.filter(|t| *t > 0).map_or(0, |t| done * 100 / t);
        if percent > shown {
            shown = percent;
            let _ = app.emit("update-progress", percent);
        }
    };
    let installer = update.download(progress, || {}).await.map_err(|e| e.to_string())?;
    update.install(installer).map_err(|e| e.to_string())
}
