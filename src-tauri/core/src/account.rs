//! The optional account, as in the Android app's AccountRepository.kt. Signing in remembers the Google account here. If
//! the server already has the account it also gives a session. The server only gets an account when the person asks
//! for sync, and notes only sync once that is approved.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::store::{Result, Store};
use crate::sync::{sync, Db, SyncError};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HttpError {
    /// The server answered with an error; `code` is the `error` field of its JSON, if it had one.
    #[error("HTTP {status} {code:?}")]
    Status { status: u16, code: Option<String> },
    #[error("network: {0}")]
    Network(String),
    /// The reply wasn't the agreed shape. Not worth trying again.
    #[error("unexpected reply: {0}")]
    Format(String),
}

/// Decided on the server, by hand; the app can only ask.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncAccess {
    #[default]
    None,
    Requested,
    Approved,
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AuthMode {
    /// Answers 404 `unknown_user`, and stores nothing, for an account the server doesn't have.
    SignIn,
    RequestSync,
}

impl AuthMode {
    pub fn name(self) -> &'static str {
        match self {
            AuthMode::SignIn => "signIn",
            AuthMode::RequestSync => "requestSync",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuthSession {
    pub token: String,
    pub expires_at: i64,
    pub user_id: String,
    pub access: SyncAccess,
}

/// The Notenest backend.
pub trait Server {
    fn authenticate(&self, id_token: &str, mode: AuthMode) -> std::result::Result<AuthSession, HttpError>;
    fn me(&self, token: &str) -> std::result::Result<SyncAccess, HttpError>;
    fn delete_me(&self, token: &str) -> std::result::Result<(), HttpError>;
    fn sync(&self, token: &str, body: &str) -> std::result::Result<String, HttpError>;
}

fn access_of(user: &Value) -> SyncAccess {
    // A server from before sync needed approval says nothing, and lets everyone sync.
    let Some(status) = user.get("syncStatus") else { return SyncAccess::Approved };
    serde_json::from_value(status.clone()).unwrap_or_default()
}

pub fn parse_auth_session(text: &str) -> std::result::Result<AuthSession, HttpError> {
    let read = || {
        let root: Value = serde_json::from_str(text).ok()?;
        let expires = OffsetDateTime::parse(root.get("expiresAt")?.as_str()?, &Rfc3339).ok()?;
        Some(AuthSession {
            token: root.get("token")?.as_str()?.into(),
            expires_at: expires.unix_timestamp() * 1000,
            user_id: root.get("user")?.get("id")?.as_str()?.into(),
            access: access_of(root.get("user")?),
        })
    };
    read().ok_or_else(|| HttpError::Format("sign-in".into()))
}

pub fn parse_sync_access(text: &str) -> std::result::Result<SyncAccess, HttpError> {
    serde_json::from_str(text).map(|user| access_of(&user)).map_err(|e| HttpError::Format(e.to_string()))
}

pub fn parse_error_code(text: &str) -> Option<String> {
    serde_json::from_str::<Value>(text).ok()?.get("error")?.as_str().map(str::to_owned)
}

/// What Google said about the account. Only shown in Settings: the server reads the email from the ID token.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: Option<String>,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Session {
    token: String,
    expires_at: i64,
    user_id: String,
    access: SyncAccess,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub profile: Profile,
    /// None when the server doesn't have this account.
    session: Option<Session>,
    /// Google's standing permission for Drive, from when the person agreed to it on this PC.
    #[serde(default)]
    drive_token: Option<String>,
}

impl Account {
    fn new(profile: &Profile, session: Option<AuthSession>) -> Account {
        let session = session.map(|s| Session { token: s.token, expires_at: s.expires_at, user_id: s.user_id, access: s.access });
        Account { profile: profile.clone(), session, drive_token: None }
    }
    pub fn access(&self) -> SyncAccess {
        self.session.as_ref().map_or(SyncAccess::None, |s| s.access)
    }
    pub fn has_server_account(&self) -> bool {
        self.session.is_some()
    }
}

impl Store {
    /// None when signed out, which an expired session also is.
    pub fn account(&mut self) -> Result<Option<Account>> {
        let sealed: Option<String> = self.db.query_row("SELECT sealed FROM account WHERE id = 0", [], |r| r.get(0)).optional()?;
        let account = sealed
            .and_then(|s| STANDARD.decode(s).ok())
            .and_then(|s| self.protect.unprotect(&s))
            .and_then(|s| serde_json::from_slice::<Account>(&s).ok());
        let now = self.now();
        if account.as_ref().and_then(|a| a.session.as_ref()).is_some_and(|s| s.expires_at <= now) {
            self.sign_out()?;
            return Ok(None);
        }
        Ok(account)
    }

    fn put_account(&mut self, account: &Account) -> Result<()> {
        let sealed = self.protect.protect(&serde_json::to_vec(account)?).ok_or(crate::store::Error::Crypto("Windows couldn't protect the sign-in"))?;
        self.db.execute("INSERT OR REPLACE INTO account (id, sealed) VALUES (0, ?1)", [STANDARD.encode(sealed)])?;
        Ok(())
    }

    /// Sync state stays, under the account it belongs to, so signing back in carries on. What is known about Drive
    /// goes, as it only means something for this account, except which versions of the notes came from here. Google's permission isn't revoked: that would take it from
    /// the person's phones too.
    pub fn sign_out(&mut self) -> Result<()> {
        self.db.execute("DELETE FROM account", [])?;
        self.forget_drive()
    }

    pub fn drive_token(&mut self) -> Result<Option<String>> {
        Ok(self.account()?.and_then(|a| a.drive_token))
    }

    /// Kept only for the account it was given for; false when that one isn't signed in any more.
    pub fn set_drive_token(&mut self, email: Option<&str>, token: Option<String>) -> Result<bool> {
        let Some(account) = self.account()?.filter(|a| a.profile.email.as_deref() == email) else { return Ok(false) };
        self.put_account(&Account { drive_token: token, ..account })?;
        Ok(true)
    }

    fn sign_out_session(&mut self, token: &str) -> Result<()> {
        // A newer session may have replaced it while the server was answering.
        if self.account()?.and_then(|a| a.session).is_some_and(|s| s.token == token) {
            self.sign_out()?;
        }
        Ok(())
    }
}

/// `server` is None in a build without one, where signing in only names the Google account.
pub fn sign_in(db: &impl Db, server: Option<&impl Server>, id_token: &str, profile: &Profile) -> std::result::Result<(), SyncError> {
    let session = match server.map(|s| s.authenticate(id_token, AuthMode::SignIn)) {
        None => None,
        Some(Ok(session)) => Some(session),
        Some(Err(HttpError::Status { code: Some(code), .. })) if code == "unknown_user" => None,
        Some(Err(e)) => return Err(e.into()),
    };
    db.run(|s| s.put_account(&Account::new(profile, session)))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncRequestResult {
    Sent,
    OtherAccount,
}

/// Asks the server for sync, with a fresh `id_token` that must be for the account signed in here.
pub fn request_sync(db: &impl Db, server: &impl Server, id_token: &str, profile: &Profile) -> std::result::Result<SyncRequestResult, SyncError> {
    let before = db.run(|s| s.account())?.ok_or(SyncError::Stopped)?;
    let lower = |p: &Profile| p.email.as_ref().map(|e| e.to_lowercase());
    if before.profile.email.is_some() && lower(&before.profile) != lower(profile) {
        return Ok(SyncRequestResult::OtherAccount);
    }
    let session = server.authenticate(id_token, AuthMode::RequestSync)?;
    let kept = db.run(|s| {
        // Signed out, or into another account, while the request was out.
        if s.account()?.as_ref() != Some(&before) {
            return Ok(false);
        }
        s.put_account(&Account { drive_token: before.drive_token.clone(), ..Account::new(profile, Some(session)) })?;
        Ok(true)
    })?;
    if kept { Ok(SyncRequestResult::Sent) } else { Err(SyncError::Stopped) }
}

/// Asks whether the session is still good, and whether it may sync. Only a definite no signs out; being offline
/// doesn't.
pub fn refresh_account(db: &impl Db, server: &impl Server) -> std::result::Result<(), SyncError> {
    let Some(session) = db.run(|s| s.account())?.and_then(|a| a.session) else { return Ok(()) };
    match server.me(&session.token) {
        Ok(access) => db.run(|s| {
            let Some(mut account) = s.account()? else { return Ok(()) };
            match &mut account.session {
                Some(now) if now.token == session.token => now.access = access,
                _ => return Ok(()),
            }
            s.put_account(&account)
        }),
        Err(HttpError::Status { status: 401, .. }) => db.run(|s| s.sign_out_session(&session.token)),
        Err(_) => Ok(()),
    }
}

/// Deletes the account on the server, then signs out and forgets the sync state. Notes stay. `stop` must make a
/// running sync give up before its next write. False, with nothing changed, when the server couldn't be reached.
pub fn delete_account(db: &impl Db, server: &impl Server, stop: impl Fn()) -> std::result::Result<bool, SyncError> {
    let Some(session) = db.run(|s| s.account())?.and_then(|a| a.session) else { return Ok(false) };
    stop();
    match server.delete_me(&session.token) {
        // 401 also means it is gone.
        Ok(()) | Err(HttpError::Status { status: 401, .. }) => {}
        Err(_) => return Ok(false),
    }
    db.run(|s| s.sign_out())?;
    // One started meanwhile would put this account's name back on the sync state.
    stop();
    db.run(|s| s.forget_sync())?;
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncOutcome {
    Done,
    /// A network or server problem that may pass by itself.
    Retry,
    Failed,
    SignedOut,
    /// Not signed in, or not approved.
    Off,
    Stopped,
}

/// One sync attempt for the signed-in account. `db` gives up with `Stopped` once the sync is no longer wanted.
pub fn run_sync(db: &impl Db, server: &impl Server) -> SyncOutcome {
    let session = match db.run(|s| s.account()) {
        Ok(account) => account.and_then(|a| a.session).filter(|s| s.access == SyncAccess::Approved),
        Err(_) => return SyncOutcome::Failed,
    };
    let Some(session) = session else { return SyncOutcome::Off };
    match sync(db, server, &session.token, &session.user_id) {
        Ok(()) => SyncOutcome::Done,
        Err(SyncError::Stopped) => SyncOutcome::Stopped,
        Err(SyncError::Http(HttpError::Status { status: 401, .. })) => {
            let _ = db.run(|s| s.sign_out_session(&session.token));
            SyncOutcome::SignedOut
        }
        Err(SyncError::Http(HttpError::Status { status: 403, .. })) => {
            let _ = refresh_account(db, server);
            SyncOutcome::Failed
        }
        Err(SyncError::Http(HttpError::Status { status: 500.., .. } | HttpError::Network(_))) => SyncOutcome::Retry,
        Err(_) => SyncOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;
    use crate::sync::tests::{Device, FakeServer};

    const NOW: i64 = 1_000;

    struct FakeAccounts {
        /// None for an account the server doesn't have.
        access: Cell<Option<SyncAccess>>,
        fail: RefCell<Option<HttpError>>,
        deleted: Cell<bool>,
    }

    impl FakeAccounts {
        fn new(access: Option<SyncAccess>) -> FakeAccounts {
            FakeAccounts { access: Cell::new(access), fail: RefCell::new(None), deleted: Cell::new(false) }
        }
        fn check(&self) -> std::result::Result<(), HttpError> {
            self.fail.borrow().clone().map_or(Ok(()), Err)
        }
    }

    impl Server for FakeAccounts {
        fn authenticate(&self, id_token: &str, mode: AuthMode) -> std::result::Result<AuthSession, HttpError> {
            self.check()?;
            if mode == AuthMode::RequestSync && self.access.get().is_none() {
                self.access.set(Some(SyncAccess::Requested));
            }
            let access = self.access.get().ok_or(HttpError::Status { status: 404, code: Some("unknown_user".into()) })?;
            Ok(AuthSession { token: format!("session for {id_token}"), expires_at: NOW + 5_000, user_id: "u1".into(), access })
        }
        fn me(&self, _: &str) -> std::result::Result<SyncAccess, HttpError> {
            self.check()?;
            Ok(self.access.get().unwrap_or_default())
        }
        fn delete_me(&self, _: &str) -> std::result::Result<(), HttpError> {
            self.check()?;
            self.deleted.set(true);
            Ok(())
        }
        fn sync(&self, _: &str, _: &str) -> std::result::Result<String, HttpError> {
            self.check()?;
            Ok(r#"{"cursor":1,"more":false}"#.into())
        }
    }

    fn device() -> Device {
        Device::new(&Rc::new(FakeServer::default()), NOW)
    }
    fn mia() -> Profile {
        Profile { name: Some("Mia".into()), email: Some("Mia@example.com".into()) }
    }
    fn status(status: u16) -> Option<HttpError> {
        Some(HttpError::Status { status, code: None })
    }
    fn account(d: &Device) -> Option<Account> {
        d.with(|s| s.account())
    }

    #[test]
    fn an_account_the_server_does_not_have_stays_on_this_pc() {
        let (d, server) = (device(), FakeAccounts::new(None));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        let a = account(&d).unwrap();
        assert_eq!((a.profile.clone(), a.has_server_account(), a.access()), (mia(), false, SyncAccess::None));
        assert_eq!(run_sync(&d.db, &server), SyncOutcome::Off);
    }

    #[test]
    fn a_failed_sign_in_stays_signed_out() {
        let (d, server) = (device(), FakeAccounts::new(None));
        *server.fail.borrow_mut() = Some(HttpError::Network("offline".into()));
        assert!(sign_in(&d.db, Some(&server), "t", &mia()).is_err());
        assert_eq!(account(&d), None);
    }

    #[test]
    fn the_session_is_not_readable_on_disk() {
        let (d, server) = (device(), FakeAccounts::new(Some(SyncAccess::Approved)));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        let stored: String = d.with(|s| Ok(s.db.query_row("SELECT sealed FROM account", [], |r| r.get(0))?));
        assert!(!String::from_utf8_lossy(&STANDARD.decode(stored).unwrap()).contains("session for"));
    }

    #[test]
    fn asking_for_sync_waits_for_approval() {
        let (d, server) = (device(), FakeAccounts::new(None));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        let same = Profile { email: Some("mia@EXAMPLE.com".into()), ..mia() };
        assert_eq!(request_sync(&d.db, &server, "t2", &same).unwrap(), SyncRequestResult::Sent);
        assert_eq!(account(&d).unwrap().access(), SyncAccess::Requested);
        assert_eq!(run_sync(&d.db, &server), SyncOutcome::Off);

        server.access.set(Some(SyncAccess::Approved));
        refresh_account(&d.db, &server).unwrap();
        assert_eq!(account(&d).unwrap().access(), SyncAccess::Approved);
        assert_eq!(run_sync(&d.db, &server), SyncOutcome::Done);
    }

    #[test]
    fn another_google_account_cannot_ask_for_this_one() {
        let (d, server) = (device(), FakeAccounts::new(None));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        let other = Profile { name: None, email: Some("max@example.com".into()) };
        assert_eq!(request_sync(&d.db, &server, "t2", &other).unwrap(), SyncRequestResult::OtherAccount);
        assert_eq!(server.access.get(), None);
    }

    #[test]
    fn only_a_definite_no_signs_out() {
        let (d, server) = (device(), FakeAccounts::new(Some(SyncAccess::Approved)));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        for (error, outcome) in [(Some(HttpError::Network("offline".into())), SyncOutcome::Retry), (status(503), SyncOutcome::Retry), (status(400), SyncOutcome::Failed)] {
            *server.fail.borrow_mut() = error;
            assert_eq!(run_sync(&d.db, &server), outcome);
            refresh_account(&d.db, &server).unwrap();
            assert!(account(&d).is_some());
        }
        *server.fail.borrow_mut() = status(401);
        assert_eq!(run_sync(&d.db, &server), SyncOutcome::SignedOut);
        assert_eq!(account(&d), None);
    }

    #[test]
    fn an_expired_session_reads_as_signed_out() {
        let (d, server) = (device(), FakeAccounts::new(Some(SyncAccess::Approved)));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        d.at(NOW + 5_000);
        assert_eq!(account(&d), None);
    }

    #[test]
    fn deleting_the_account_keeps_the_notes_and_forgets_the_sync() {
        let (d, server) = (device(), FakeAccounts::new(Some(SyncAccess::Approved)));
        sign_in(&d.db, Some(&server), "t", &mia()).unwrap();
        d.add("Kept");
        run_sync(&d.db, &server);
        *server.fail.borrow_mut() = status(500);
        assert!(!delete_account(&d.db, &server, || {}).unwrap());
        assert!(account(&d).is_some());

        *server.fail.borrow_mut() = None;
        let stops = Cell::new(0);
        assert!(delete_account(&d.db, &server, || stops.set(stops.get() + 1)).unwrap());
        assert!(server.deleted.get() && stops.get() == 2);
        assert_eq!(account(&d), None);
        assert_eq!(d.with(|s| s.sync_info()).last_sync_at, None);
        assert_eq!(d.with(|s| s.snapshot()).notes.len(), 1);
    }

    #[test]
    fn replies_from_the_server_are_read() {
        let text = r#"{"token":"jwt","expiresAt":"2026-12-27T08:00:00.000Z","user":{"id":"u1","syncStatus":"approved"}}"#;
        assert_eq!(parse_auth_session(text).unwrap(), AuthSession { token: "jwt".into(), expires_at: 1_798_358_400_000, user_id: "u1".into(), access: SyncAccess::Approved });
        assert_eq!(parse_sync_access(r#"{"id":"u1"}"#).unwrap(), SyncAccess::Approved);
        assert_eq!(parse_sync_access(r#"{"syncStatus":"later"}"#).unwrap(), SyncAccess::None);
        assert_eq!(parse_error_code(r#"{"error":"unknown_user"}"#).as_deref(), Some("unknown_user"));
        assert!(parse_auth_session("{}").is_err());
    }
}
