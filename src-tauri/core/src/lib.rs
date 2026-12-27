//! Notenest's local notes: the same tables and rules as the Android app's database, so sync and backups can treat
//! both the same way.

mod account;
mod merge;
mod store;
mod sync;
mod vault;

pub use account::{
    delete_account, parse_auth_session, parse_error_code, parse_sync_access, refresh_account, request_sync, run_sync, sign_in, Account, AuthMode, AuthSession, HttpError, Profile, Server,
    SyncAccess, SyncOutcome, SyncRequestResult,
};
pub use store::{Error, Folder, Label, NewNote, Note, Result, Snapshot, Store};
pub use sync::{Db, SyncError, SyncInfo};
pub use vault::{PinCheck, Protect, VaultStatus};
