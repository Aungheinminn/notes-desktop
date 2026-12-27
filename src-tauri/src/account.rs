use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

use notenest_core::{self as core, Db, Result as StoreResult, Store, SyncAccess, SyncError, SyncInfo, SyncOutcome, SyncRequestResult};
use notenest_net::{GoogleClient, GoogleError, HttpServer, Page, SignedIn};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::drive::Backups;
use crate::Notes;

/// Set when the app is built; without them it works, but Settings says sign-in isn't set up.
const API_BASE_URL: Option<&str> = option_env!("NOTES_API_BASE_URL");
const GOOGLE_CLIENT_ID: Option<&str> = option_env!("NOTES_DESKTOP_CLIENT_ID");
const GOOGLE_CLIENT_SECRET: Option<&str> = option_env!("NOTES_DESKTOP_CLIENT_SECRET");

pub struct Online {
    server: Option<HttpServer>,
    pub google: Option<GoogleClient>,
    /// Where Google Drive is, when it is a stand-in for tests.
    pub test_drive: Option<String>,
    pub cancel_sign_in: AtomicBool,
    /// Moves on to make a running sync give up before its next write.
    sync_generation: AtomicU64,
    syncing: Mutex<()>,
}

impl Online {
    pub fn new() -> Online {
        let given = |value: Option<&'static str>| value.filter(|v| !v.is_empty());
        let mut google = given(GOOGLE_CLIENT_ID).zip(given(GOOGLE_CLIENT_SECRET)).map(|(id, secret)| GoogleClient::new(id, secret));
        let mut server = given(API_BASE_URL).map(HttpServer::new);
        let mut test_drive = None;
        // A stand-in for Google and the server, for tests. Only one on this very PC is ever accepted.
        if let Some(base) = std::env::var("NOTENEST_TEST_SERVER").ok().filter(|url| url.starts_with("http://127.0.0.1:")) {
            google = Some(GoogleClient::new("test-client", "test-secret").with_urls(format!("{base}/google/auth"), format!("{base}/google/token")));
            server = Some(HttpServer::new(&base));
            test_drive = Some(base);
        }
        Online { server, google, test_drive, cancel_sign_in: AtomicBool::new(false), sync_generation: AtomicU64::new(0), syncing: Mutex::new(()) }
    }

    fn stop_sync(&self) {
        self.sync_generation.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct AppDb<'a> {
    notes: &'a Notes,
    /// For long work: the counter that moves on when it should give up, and where it stood at the start.
    until: Option<(&'a AtomicU64, u64)>,
}

impl<'a> AppDb<'a> {
    pub fn until(notes: &'a Notes, counter: &'a AtomicU64) -> AppDb<'a> {
        AppDb { notes, until: Some((counter, counter.load(Ordering::SeqCst))) }
    }
}

impl Db for AppDb<'_> {
    fn run<T>(&self, step: impl FnOnce(&mut Store) -> StoreResult<T>) -> Result<T, SyncError> {
        let mut store = self.notes.0.lock().map_err(|_| SyncError::Stopped)?;
        // Checked with the store held, so nothing is written once the counter has moved and the store was free.
        if self.until.is_some_and(|(counter, at)| counter.load(Ordering::SeqCst) != at) {
            return Err(SyncError::Stopped);
        }
        Ok(step(store.as_mut().map_err(|_| SyncError::Stopped)?)?)
    }
}

pub fn db(notes: &Notes) -> AppDb<'_> {
    AppDb { notes, until: None }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    configured: bool,
    /// Whether there is a server to ask for sync.
    can_ask: bool,
    signed_in: bool,
    name: Option<String>,
    email: Option<String>,
    access: SyncAccess,
    has_server_account: bool,
    sync: SyncInfo,
}

/// What the browser tab says, in the app's language.
#[derive(Deserialize)]
pub struct PageText {
    title: String,
    done: String,
    cancelled: String,
}

impl From<PageText> for Page {
    fn from(p: PageText) -> Page {
        Page { title: p.title, done: p.done, cancelled: p.cancelled }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SignInResult {
    Ok,
    Cancelled,
    /// Google said no.
    GoogleFailed,
    /// The Notenest server couldn't be reached or said no.
    ServerFailed,
    OtherAccount,
    NotSetUp,
}

#[tauri::command(async)]
pub fn account(notes: State<'_, Notes>, online: State<'_, Online>) -> Result<AccountView, String> {
    let (account, sync) = db(&notes).run(|s| Ok((s.account()?, s.sync_info()?))).map_err(|e| e.to_string())?;
    let profile = account.as_ref().map(|a| a.profile.clone()).unwrap_or_default();
    Ok(AccountView {
        configured: online.google.is_some(),
        can_ask: online.server.is_some(),
        signed_in: account.is_some(),
        name: profile.name,
        email: profile.email,
        access: account.as_ref().map(core::Account::access).unwrap_or_default(),
        has_server_account: account.is_some_and(|a| a.has_server_account()),
        sync,
    })
}

fn ask_google(app: &AppHandle, online: &Online, page: PageText) -> Result<SignedIn, SignInResult> {
    let google = online.google.as_ref().ok_or(SignInResult::NotSetUp)?;
    online.cancel_sign_in.store(false, Ordering::SeqCst);
    let page = page.into();
    let open = |url: &str| app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string());
    google.sign_in(&page, open, || online.cancel_sign_in.load(Ordering::SeqCst)).map_err(|e| match e {
        GoogleError::Cancelled => SignInResult::Cancelled,
        GoogleError::Offline | GoogleError::NeedsPerson | GoogleError::Failed(_) => SignInResult::GoogleFailed,
    })
}

#[tauri::command(async)]
pub fn sign_in(app: AppHandle, notes: State<'_, Notes>, online: State<'_, Online>, page: PageText) -> SignInResult {
    let google = match ask_google(&app, &online, page) {
        Ok(google) => google,
        Err(result) => return result,
    };
    match core::sign_in(&db(&notes), online.server.as_ref(), &google.id_token, &google.profile) {
        Ok(()) => SignInResult::Ok,
        Err(_) => SignInResult::ServerFailed,
    }
}

/// The server only believes a fresh Google token, so this goes through the browser again.
#[tauri::command(async)]
pub fn request_sync(app: AppHandle, notes: State<'_, Notes>, online: State<'_, Online>, page: PageText) -> SignInResult {
    let Some(server) = &online.server else { return SignInResult::NotSetUp };
    let google = match ask_google(&app, &online, page) {
        Ok(google) => google,
        Err(result) => return result,
    };
    match core::request_sync(&db(&notes), server, &google.id_token, &google.profile) {
        Ok(SyncRequestResult::Sent) => SignInResult::Ok,
        Ok(SyncRequestResult::OtherAccount) => SignInResult::OtherAccount,
        Err(_) => SignInResult::ServerFailed,
    }
}

#[tauri::command]
pub fn cancel_sign_in(online: State<'_, Online>) {
    online.cancel_sign_in.store(true, Ordering::SeqCst);
}

#[tauri::command(async)]
pub fn refresh_account(notes: State<'_, Notes>, online: State<'_, Online>) -> Result<(), String> {
    let Some(server) = &online.server else { return Ok(()) };
    core::refresh_account(&db(&notes), server).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn sign_out(notes: State<'_, Notes>, online: State<'_, Online>, backups: State<'_, Backups>) -> Result<(), String> {
    online.stop_sync();
    backups.stop();
    db(&notes).run(|s| s.sign_out()).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn delete_account(notes: State<'_, Notes>, online: State<'_, Online>, backups: State<'_, Backups>) -> Result<bool, String> {
    let Some(server) = &online.server else { return Ok(false) };
    let gone = core::delete_account(&db(&notes), server, || online.stop_sync()).map_err(|e| e.to_string())?;
    if gone {
        backups.stop();
    }
    Ok(gone)
}

#[tauri::command(async)]
pub fn stop_sync(online: State<'_, Online>) {
    online.stop_sync();
}

/// One attempt. Answers "stopped" when another is still running.
#[tauri::command(async)]
pub fn sync(notes: State<'_, Notes>, online: State<'_, Online>) -> SyncOutcome {
    let Some(server) = &online.server else { return SyncOutcome::Off };
    let Ok(_running) = online.syncing.try_lock() else { return SyncOutcome::Stopped };
    core::run_sync(&AppDb::until(&notes, &online.sync_generation), server)
}
