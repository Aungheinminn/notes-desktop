//! Notenest's local notes: the same tables and rules as the Android app's database, so sync and backups can treat
//! both the same way.

mod account;
mod backup;
mod drive;
mod kashy;
mod merge;
mod mirror;
mod recovery;
mod richdoc;
mod store;
mod sync;
mod vault;

pub use account::{
    delete_account, parse_auth_session, parse_error_code, parse_sync_access, refresh_account, request_sync, run_sync, sign_in, Account, AuthMode, AuthSession, HttpError, Profile, Server,
    SyncAccess, SyncOutcome, SyncRequestResult,
};
pub use drive::{adopt, auto_backup, back_up, back_up_locked, create_recovery_key, reset_key, restore, AutoResult, Drive, DriveOutcome, DriveStatus, LockedChanges, NewKey};
pub use kashy::{program_in, Kashy, NewPayment, Payment, Spending, Wallet};
pub use merge::{RestoreMode, RestoreSummary};
pub use store::{Error, Folder, Label, NewNote, Note, Result, Snapshot, Store};
pub use sync::{Db, SyncError, SyncInfo};
pub use vault::{AdoptResult, PinCheck, Protect, VaultKeys, VaultStatus};
pub use recovery::opens_key_file;
