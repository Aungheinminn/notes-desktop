//! Notenest's local notes: the same tables and rules as the Android app's database, so sync and backups can treat
//! both the same way.

mod store;
mod vault;

pub use store::{Error, Folder, Label, NewNote, Note, Result, Snapshot, Store};
pub use vault::{PinCheck, Protect, VaultStatus};
