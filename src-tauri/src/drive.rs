use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use notenest_core::{self as core, AdoptResult, AutoResult, Db, DriveOutcome, DriveStatus, HttpError, NewKey, RestoreMode, SyncError, VaultKeys};
use notenest_net::{GoogleDrive, GoogleError};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;

use crate::account::{db, AppDb, Online, PageText};
use crate::{security, Notes};

/// A token this close to its end isn't used for a new backup.
const TOKEN_MARGIN: Duration = Duration::from_secs(10 * 60);

struct Token {
    text: String,
    email: String,
    until: Instant,
}

/// What a backup needs between its steps. Nothing here is written down.
#[derive(Default)]
pub struct Backups {
    token: Mutex<Option<Token>>,
    /// The open vault's keys, from when the PIN was checked until the step they were asked for.
    keys: Mutex<Option<VaultKeys>>,
    /// Another device's key file, while its recovery key is being asked for.
    key_file: Mutex<Option<String>>,
    /// Automatic and manual backups can overlap, and each reads Drive, merges, then writes it.
    running: Mutex<()>,
    generation: AtomicU64,
}

fn hold<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Backups {
    /// For signing out: running work gives up before its next write, and everything kept for the account goes.
    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        *hold(&self.token) = None;
        *hold(&self.keys) = None;
        *hold(&self.key_file) = None;
    }

    fn token_for(&self, email: &str) -> Option<String> {
        hold(&self.token).as_ref().filter(|t| t.email == email && t.until > Instant::now() + TOKEN_MARGIN).map(|t| t.text.clone())
    }

    fn keep_token(&self, email: &str, text: String, lasts: Duration) {
        *hold(&self.token) = Some(Token { text, email: email.into(), until: Instant::now() + lasts });
    }
}

/// The signed-in account's email. Nothing about Drive works without one.
fn signed_in(notes: &Notes) -> Option<String> {
    db(notes).run(|s| s.account()).ok().flatten().and_then(|a| a.profile.email)
}

fn drive(online: &Online, token: &str) -> GoogleDrive {
    let drive = GoogleDrive::new(token);
    match &online.test_drive {
        Some(base) => drive.with_urls(format!("{base}/drive/v3"), format!("{base}/upload/drive/v3")),
        None => drive,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessResult {
    Ok,
    Cancelled,
    Failed,
    Offline,
    OtherAccount,
    SignedOut,
}

/// Renews access quietly. Ok(None) when only the person can give it.
fn renew(notes: &Notes, online: &Online, backups: &Backups, email: &str) -> Result<Option<String>, AccessResult> {
    if let Some(token) = backups.token_for(email) {
        return Ok(Some(token));
    }
    let google = online.google.as_ref().ok_or(AccessResult::Failed)?;
    let Some(refresh) = db(notes).run(|s| s.drive_token()).map_err(|_| AccessResult::Failed)? else { return Ok(None) };
    match google.renew_drive(&refresh) {
        Ok(access) => {
            backups.keep_token(email, access.access_token.clone(), access.lasts);
            Ok(Some(access.access_token))
        }
        Err(GoogleError::NeedsPerson) => Ok(None),
        Err(GoogleError::Offline) => Err(AccessResult::Offline),
        Err(_) => Err(AccessResult::Failed),
    }
}

fn ask(app: &AppHandle, notes: &Notes, online: &Online, backups: &Backups, email: &str, page: PageText) -> AccessResult {
    let Some(google) = &online.google else { return AccessResult::Failed };
    let _ = app.emit("drive-browser", ());
    online.cancel_sign_in.store(false, Ordering::SeqCst);
    let open = |url: &str| app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string());
    let access = match google.ask_for_drive(email, &page.into(), open, || online.cancel_sign_in.load(Ordering::SeqCst)) {
        Ok(access) => access,
        Err(GoogleError::Cancelled) => return AccessResult::Cancelled,
        Err(GoogleError::Offline) => return AccessResult::Offline,
        Err(_) => return AccessResult::Failed,
    };
    // Another account's Drive would get this one's notes.
    if access.email.as_ref().is_none_or(|e| !e.eq_ignore_ascii_case(email)) {
        return AccessResult::OtherAccount;
    }
    match db(notes).run(|s| s.set_drive_token(Some(email), access.refresh_token)) {
        Ok(true) => {
            backups.keep_token(email, access.access_token, access.lasts);
            AccessResult::Ok
        }
        Ok(false) => AccessResult::SignedOut,
        Err(_) => AccessResult::Failed,
    }
}

/// Makes sure the next Drive step has access, asking in the browser when Google wants the person.
#[tauri::command(async)]
pub fn drive_access(app: AppHandle, notes: State<'_, Notes>, online: State<'_, Online>, backups: State<'_, Backups>, page: PageText) -> AccessResult {
    let Some(email) = signed_in(&notes) else { return AccessResult::SignedOut };
    match renew(&notes, &online, &backups, &email) {
        Ok(Some(_)) => AccessResult::Ok,
        Ok(None) => ask(&app, &notes, &online, &backups, &email, page),
        Err(result) => result,
    }
}

#[tauri::command(async)]
pub fn drive_status(notes: State<'_, Notes>) -> Result<DriveStatus, String> {
    db(&notes).run(|s| s.drive_status()).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Task {
    BackUp,
    BackUpLocked,
    Restore { mode: RestoreMode },
    CreateRecoveryKey,
    ResetKey,
}

fn failure(reason: &str) -> Value {
    json!({ "kind": "failed", "reason": reason })
}

/// Windows Hello's secret, to keep its copy working through a key reset. None drops the copy, which is only fine
/// while a PIN can still open the notes.
fn hello_for_reset(notes: &Notes, keys: &VaultKeys) -> Result<Option<[u8; 32]>, SyncError> {
    let (status, challenge) = db(notes).run(|s| Ok((s.vault_status()?, s.device_challenge()?)))?;
    if !status.has_device_copy || keys.has_device() {
        return Ok(None);
    }
    Ok(security::hello_secret(&challenge, false).ok())
}

fn run(notes: &Notes, online: &Online, backups: &Backups, task: Task) -> Result<Value, SyncError> {
    let Some(token) = signed_in(notes).and_then(|email| backups.token_for(&email)) else { return Ok(failure("signedOut")) };
    let drive = drive(online, &token);
    let at = AppDb::until(notes, &backups.generation);
    let new_key = |key: NewKey| match key {
        NewKey::Made(code) => json!({ "kind": "newKey", "code": code }),
        NewKey::NeedsKeyFromDrive(file) => {
            *hold(&backups.key_file) = Some(file);
            json!({ "kind": "needsKeyFromDrive" })
        }
    };
    let outcome = match task {
        Task::BackUp => core::back_up(&at, &drive)?,
        Task::BackUpLocked => core::back_up_locked(&at, &drive)?,
        Task::Restore { mode } => core::restore(&at, &drive, mode)?,
        Task::CreateRecoveryKey | Task::ResetKey => {
            let Some(keys) = hold(&backups.keys).take() else { return Ok(failure("vaultClosed")) };
            if matches!(task, Task::CreateRecoveryKey) {
                return Ok(new_key(core::create_recovery_key(&at, &drive, &keys)?));
            }
            let device = hello_for_reset(notes, &keys)?;
            return Ok(new_key(core::reset_key(&at, &drive, &keys, device.as_ref())?));
        }
    };
    if let DriveOutcome::NeedsKeyFromDrive { key_file } = &outcome {
        *hold(&backups.key_file) = Some(key_file.clone());
    }
    Ok(serde_json::to_value(outcome).map_err(core::Error::from)?)
}

/// One step with Drive, after `drive_access`. Answers a `DriveOutcome`, a new recovery key, or why it failed.
#[tauri::command(async)]
pub fn drive_task(notes: State<'_, Notes>, online: State<'_, Online>, backups: State<'_, Backups>, task: Task) -> Value {
    let _running = hold(&backups.running);
    run(&notes, &online, &backups, task).unwrap_or_else(|e| match e {
        SyncError::Stopped => failure("signedOut"),
        SyncError::Http(HttpError::Status { status: 401 | 403, .. }) => {
            *hold(&backups.token) = None;
            failure("access")
        }
        SyncError::Http(_) => failure("offline"),
        SyncError::Store(core::Error::Backup(_) | core::Error::KeyFile(_)) => failure("unreadable"),
        SyncError::Store(_) => failure("other"),
    })
}

/// Takes the keys while the vault is open, so the PIN screen can close it before the work starts.
#[tauri::command(async)]
pub fn drive_hold_keys(notes: State<'_, Notes>, backups: State<'_, Backups>) -> bool {
    let keys = db(&notes).run(|s| Ok(s.vault_keys())).ok().flatten();
    let held = keys.is_some();
    *hold(&backups.keys) = keys;
    held
}

/// Whether this is the recovery key Drive's key file asks for. None when the file is damaged.
#[tauri::command(async)]
pub fn drive_check_code(backups: State<'_, Backups>, code: String) -> Option<bool> {
    let file = hold(&backups.key_file).clone()?;
    core::opens_key_file(&file, &code).ok()
}

/// Moves this PC onto the key pair in Drive. `pin` is for a PC that has none yet.
#[tauri::command(async)]
pub fn drive_adopt(notes: State<'_, Notes>, backups: State<'_, Backups>, code: String, pin: Option<String>) -> Result<AdoptResult, String> {
    let file = hold(&backups.key_file).clone().ok_or("no key file")?;
    let keys = hold(&backups.keys).take();
    let result = core::adopt(&db(&notes), &file, &code, keys.as_ref(), pin.as_deref()).map_err(|e| e.to_string())?;
    if result == AdoptResult::Done {
        *hold(&backups.key_file) = None;
    }
    Ok(result)
}

/// One backup nobody asked for. It never opens the browser or asks anything: when it would have to, it pauses.
#[tauri::command(async)]
pub fn drive_auto(notes: State<'_, Notes>, online: State<'_, Online>, backups: State<'_, Backups>) -> AutoResult {
    let Some(email) = signed_in(&notes) else { return AutoResult::Skipped };
    if online.google.is_none() {
        return AutoResult::Skipped;
    }
    if !security::good_time_for_backup() {
        return AutoResult::Retry;
    }
    let _running = hold(&backups.running);
    let at = AppDb::until(&notes, &backups.generation);
    match renew(&notes, &online, &backups, &email) {
        Ok(Some(token)) => core::auto_backup(&at, &drive(&online, &token)),
        Ok(None) => match at.run(|s| s.pause_auto_backup()) {
            Ok(()) => AutoResult::Paused,
            Err(_) => AutoResult::Skipped,
        },
        Err(_) => AutoResult::Retry,
    }
}

/// Keeps the recovery key out of the clipboard history. Returns a number for `clear_clipboard`.
#[tauri::command(async)]
pub fn copy_secret(text: String) -> Option<u32> {
    security::copy_secret(&text)
}

#[tauri::command(async)]
pub fn clear_clipboard(copied: u32) {
    security::clear_clipboard(copied);
}
