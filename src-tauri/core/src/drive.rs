//! Backs up to and restores from the app's hidden Google Drive folder, as the Android app's DriveSync.kt does. Every
//! device signed in to the same Google account shares one vault key pair, kept in Drive behind the recovery key, so
//! locked notes from any of them open on the others.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::account::HttpError;
use crate::backup::{Backup, BACKUP_NAME, LOCKED_NAME, PREVIOUS_NAME};
use crate::merge::{RestoreMode, RestoreSummary};
use crate::mirror::{remove_locked, sync_copy};
use crate::recovery::{new_recovery_key, KeyFile, KEY_FILE_NAME};
use crate::store::{Error, Result, Store};
use crate::sync::{Db, SyncError};
use crate::vault::{AdoptResult, VaultKeys};

type Http<T> = std::result::Result<T, HttpError>;
type Outcome<T> = std::result::Result<T, SyncError>;

/// The app's own files in Google Drive: by name in its hidden folder, and by id in My Drive.
pub trait Drive {
    fn read(&self, name: &str) -> Http<Option<Vec<u8>>>;
    /// Creates the file, or replaces what it holds. Drive may keep what it held before as an older version.
    fn write(&self, name: &str, bytes: &[u8], mime: &str) -> Http<()>;
    /// Uploads a new file, then deletes every older one of that name with all its versions. A cut short upload leaves
    /// the old file in place.
    fn replace(&self, name: &str, bytes: &[u8], mime: &str) -> Http<()>;
    fn delete_named(&self, name: &str) -> Http<()>;
    /// Deletes every file of that name but the newest, for when a `replace` was cut short before its deletes.
    fn delete_older(&self, name: &str) -> Http<()>;

    /// False when the item was deleted or is in the trash.
    fn is_live(&self, id: &str) -> Http<bool>;
    /// In My Drive's top level without a parent. Returns the new folder's id.
    fn create_folder(&self, name: &str, parent: Option<&str>) -> Http<String>;
    fn create_file(&self, name: &str, parent: &str, bytes: &[u8], mime: &str) -> Http<String>;
    fn update_file(&self, id: &str, bytes: &[u8], mime: &str) -> Http<()>;
    /// Renames, moves (from, to), and takes the item out of the trash.
    fn update_metadata(&self, id: &str, name: Option<&str>, moved: Option<(&str, &str)>) -> Http<()>;
    fn trash(&self, id: &str) -> Http<()>;
    /// Deletes for good, skipping the trash and dropping every version. Fine when the item is already gone.
    fn delete(&self, id: &str) -> Http<()>;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DriveOutcome {
    BackedUp {
        /// The backup is saved, but the readable copy in My Drive couldn't be brought up to date.
        copy_failed: bool,
        /// There are locked notes, and Drive already had them as they are.
        locked_same: bool,
        /// Drive already had everything, so nothing was uploaded.
        up_to_date: bool,
        /// Changes other devices had backed up, brought in first.
        from_drive: Option<RestoreSummary>,
    },
    LockedBackedUp { up_to_date: bool },
    Restored { summary: RestoreSummary },
    NoBackup,
    /// There are locked notes here and Drive has no key file yet: a recovery key has to be made first.
    NeedsRecoveryKey,
    /// Drive's locked notes were sealed by another device's key pair. Entering its recovery key moves this PC onto it.
    NeedsKeyFromDrive { #[serde(skip)] key_file: String },
    /// The backup has locked notes, but Drive has no key file that opens them.
    KeyMissing,
}

/// A recovery key that was just made, to show once.
#[derive(Debug, Clone, PartialEq)]
pub enum NewKey {
    Made(String),
    /// Drive holds another device's key pair, which must never be overwritten.
    NeedsKeyFromDrive(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LockedChanges {
    NoLockedNotes,
    Changed,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveStatus {
    pub last_backup_at: Option<i64>,
    pub last_locked_backup_at: Option<i64>,
    /// An automatic backup needs something only the person can do, such as entering the recovery key.
    pub auto_paused: bool,
    pub locked_changes: LockedChanges,
}

const LAST_BACKUP: &str = "last_backup";
const LAST_SYNC: &str = "last_sync";
const LAST_LOCKED: &str = "last_locked_backup";
const LOCKED_PRINT: &str = "locked_fingerprint";
const SEEN: &str = "seen";
const AUTO_PAUSED: &str = "auto_paused";
/// The versions of notes this PC shared with Drive before signing out. Unlike `SEEN`, it says nothing about what the
/// account's Drive has, only that such a version isn't another device's edit.
const KNOWN: &str = "known";
/// A reset key file still waiting to upload. It belongs to this PC's keys, not to the account, so it outlives it.
const PENDING_KEY_FILE: &str = "pending_key_file";

const GZIP: &str = "application/gzip";
const JSON: &str = "application/json";

fn get(db: &Connection, key: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT value FROM drive WHERE key = ?1", [key], |r| r.get(0)).optional()?)
}

fn put(db: &Connection, key: &str, value: &str) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO drive (key, value) VALUES (?1, ?2)", params![key, value])?;
    Ok(())
}

fn remove(db: &Connection, key: &str) -> Result<()> {
    db.execute("DELETE FROM drive WHERE key = ?1", [key])?;
    Ok(())
}

fn time(db: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(get(db, key)?.and_then(|v| v.parse().ok()).filter(|at| *at > 0))
}

/// What this PC and Drive had in common last: notes by the version seen, folders and labels by uid.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    notes: HashMap<String, i64>,
    folders: HashSet<String>,
    labels: HashSet<String>,
}

fn seen(db: &Connection) -> Result<Seen> {
    Ok(get(db, SEEN)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn known(db: &Connection) -> Result<HashMap<String, i64>> {
    Ok(get(db, KNOWN)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn known_in(db: &Connection, remote: &Backup) -> Result<HashSet<String>> {
    let known = known(db)?;
    Ok(remote.notes.iter().filter(|n| known.get(&n.uid) == Some(&n.changed_at)).map(|n| n.uid.clone()).collect())
}

/// With `replace`, `backup` is everything this PC and Drive now have in common.
fn put_seen(db: &Connection, backup: &Backup, replace: bool) -> Result<()> {
    let mut all = if replace { Seen::default() } else { seen(db)? };
    all.notes.extend(backup.notes.iter().map(|n| (n.uid.clone(), n.changed_at)));
    all.folders.extend(backup.folders.iter().map(|f| f.uid.clone()));
    all.labels.extend(backup.labels.iter().map(|l| l.uid.clone()));
    put(db, SEEN, &serde_json::to_string(&all)?)
}

fn put_locked(db: &Connection, locked: &Backup, uploaded: bool) -> Result<()> {
    if locked.notes.is_empty() {
        remove(db, LOCKED_PRINT)?;
        return remove(db, LAST_LOCKED);
    }
    put(db, LOCKED_PRINT, &locked.fingerprint()?)?;
    if uploaded || time(db, LAST_LOCKED)?.is_none() {
        put(db, LAST_LOCKED, &locked.exported_at.to_string())?;
    }
    Ok(())
}

impl Store {
    pub fn drive_status(&self) -> Result<DriveStatus> {
        let locked = self.backup()?.only_locked();
        let locked_changes = if locked.notes.is_empty() {
            LockedChanges::NoLockedNotes
        } else if get(&self.db, LOCKED_PRINT)? == Some(locked.fingerprint()?) {
            LockedChanges::Unchanged
        } else {
            LockedChanges::Changed
        };
        Ok(DriveStatus {
            last_backup_at: time(&self.db, LAST_BACKUP)?,
            last_locked_backup_at: time(&self.db, LAST_LOCKED)?,
            auto_paused: get(&self.db, AUTO_PAUSED)?.is_some(),
            locked_changes,
        })
    }

    pub(crate) fn forget_drive(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        let seen = seen(&tx)?.notes;
        if !seen.is_empty() {
            let mut known = known(&tx)?;
            known.extend(seen);
            put(&tx, KNOWN, &serde_json::to_string(&known)?)?;
        }
        tx.execute("DELETE FROM drive WHERE key NOT IN (?1, ?2)", [PENDING_KEY_FILE, KNOWN])?;
        Ok(tx.commit()?)
    }

    pub fn pause_auto_backup(&mut self) -> Result<()> {
        put(&self.db, AUTO_PAUSED, "1")
    }

    fn has_locked_notes(&self) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS (SELECT 1 FROM notes WHERE locked = 1)", [], |r| r.get(0))?)
    }
}

fn upload_pending_key_file(db: &impl Db, drive: &impl Drive) -> Outcome<()> {
    let Some(file) = db.run(|s| get(&s.db, PENDING_KEY_FILE))? else { return Ok(()) };
    drive.replace(KEY_FILE_NAME, file.as_bytes(), JSON)?;
    db.run(|s| remove(&s.db, PENDING_KEY_FILE))
}

/// An old-format key file reads as none, so the next backup makes a new recovery key in its place.
fn read_key_file(drive: &impl Drive) -> Http<Option<String>> {
    Ok(drive.read(KEY_FILE_NAME)?.map(|b| String::from_utf8_lossy(&b).into_owned()).filter(|text| KeyFile::is_current(text)))
}

/// None when there is no such file or it can't be read, and either way it should be written again.
fn read_part(drive: &impl Drive, name: &str) -> Http<Option<Backup>> {
    Ok(drive.read(name)?.and_then(|bytes| Backup::decode(&bytes).ok()))
}

/// What has to happen about the recovery key before the locked notes here can go to Drive, if anything.
fn needs_key(db: &impl Db, drive: &impl Drive) -> Outcome<Option<DriveOutcome>> {
    let (has_locked, key_id) = db.run(|s| Ok((s.has_locked_notes()?, s.key_id()?)))?;
    if !has_locked {
        return Ok(None);
    }
    let Some(remote) = read_key_file(drive)? else {
        return Ok(key_id.map(|_| DriveOutcome::NeedsRecoveryKey));
    };
    let same = key_id == Some(KeyFile::parse(&remote)?.key_id()?);
    Ok((!same).then_some(DriveOutcome::NeedsKeyFromDrive { key_file: remote }))
}

/// Brings in what other devices saved to these files since this PC last synced, so its backup doesn't drop their
/// changes. A note already seen at the same version is left out, so this PC's own uploads don't count as changes and
/// what it deleted for good doesn't come back. Locked notes are only taken when sealed for this PC's key pair.
fn merge_from_drive(db: &impl Db, drive: &impl Drive, names: &[&str]) -> Outcome<Option<RestoreSummary>> {
    let key_id = db.run(|s| s.key_id())?;
    let mut remote: Option<Backup> = None;
    for name in names {
        let Some(part) = read_part(drive, name)? else { continue };
        let part = if key_id.is_some() && part.vault_key_id == key_id { part } else { Backup { notes: part.notes.into_iter().filter(|n| !n.locked).collect(), ..part } };
        remote = Some(match remote {
            Some(first) => first.joined_with(part),
            None => part,
        });
    }
    let Some(remote) = remote else { return Ok(None) };
    db.run(|s| {
        let seen = seen(&s.db)?;
        let here = s.backup()?;
        let folders: HashSet<&str> = here.folders.iter().map(|f| f.uid.as_str()).collect();
        let labels: HashSet<&str> = here.labels.iter().map(|l| l.uid.as_str()).collect();
        let fresh = Backup {
            folders: remote.folders.iter().filter(|f| folders.contains(f.uid.as_str()) || !seen.folders.contains(&f.uid)).cloned().collect(),
            labels: remote.labels.iter().filter(|l| labels.contains(l.uid.as_str()) || !seen.labels.contains(&l.uid)).cloned().collect(),
            notes: remote.notes.iter().filter(|n| seen.notes.get(&n.uid) != Some(&n.changed_at)).cloned().collect(),
            ..remote.clone()
        };
        let new_names = fresh.folders.iter().any(|f| !folders.contains(f.uid.as_str())) || fresh.labels.iter().any(|l| !labels.contains(l.uid.as_str()));
        if fresh.notes.is_empty() && !new_names {
            return Ok(None);
        }
        let last_sync = time(&s.db, LAST_SYNC)?.unwrap_or(0);
        let known = known_in(&s.db, &fresh)?;
        let summary = s.restore_backup(fresh, RestoreMode::Merge, last_sync, &known)?;
        Ok(Some(summary).filter(|s| new_names || *s != RestoreSummary::default()))
    })
}

/// Returns false, uploading nothing, when Drive's copy already has the same content. A locked file with no notes left
/// is deleted instead.
fn save_part(drive: &impl Drive, part: &Backup, name: &str) -> Outcome<bool> {
    if read_part(drive, name)?.is_some_and(|current| current.has_same_content(part)) {
        drive.delete_older(name)?;
        return Ok(false);
    }
    // A note locked since the last backup must not stay readable in an older copy or file version.
    if name == LOCKED_NAME && part.notes.is_empty() {
        drive.delete_named(name)?;
    } else {
        drive.replace(name, &part.encode()?, GZIP)?;
    }
    Ok(true)
}

struct LockedSave {
    uploaded: bool,
    kept_unlocked: bool,
}

/// Notes in Drive's locked file that are unlocked here (`open`) stay in it, as the main file may not have them yet.
fn save_locked(drive: &impl Drive, locked: &Backup, open: &Backup, key_id: Option<&str>) -> Outcome<LockedSave> {
    let remote = read_part(drive, LOCKED_NAME)?;
    let ours = remote.as_ref().filter(|r| r.vault_key_id.is_some() && r.vault_key_id.as_deref() == key_id);
    if locked.notes.is_empty() && ours.is_none() {
        // Another device's locked notes aren't this one's to delete, unless they are sealed for a key pair that was
        // since reset: Drive's key file is then this PC's, and nothing should stay open to the old key.
        let orphaned = remote.is_some()
            && key_id.is_some()
            && match read_key_file(drive)? {
                Some(file) => Some(KeyFile::parse(&file)?.key_id()?).as_deref() == key_id,
                None => false,
            };
        if orphaned {
            drive.delete_named(LOCKED_NAME)?;
        }
        return Ok(LockedSave { uploaded: orphaned, kept_unlocked: false });
    }
    let open_uids: HashSet<&str> = open.notes.iter().map(|n| n.uid.as_str()).collect();
    let kept = ours.map(|o| o.keep_notes(|n| open_uids.contains(n.uid.as_str()))).filter(|k| !k.notes.is_empty());
    let kept_unlocked = kept.is_some();
    let part = match kept {
        Some(kept) => locked.clone().joined_with(kept),
        None => locked.clone(),
    };
    Ok(LockedSave { uploaded: save_part(drive, &part, LOCKED_NAME)?, kept_unlocked })
}

/// Uploads only what Drive doesn't already have, and brings the readable copy in My Drive up to date.
pub fn back_up(db: &impl Db, drive: &impl Drive) -> Outcome<DriveOutcome> {
    upload_pending_key_file(db, drive)?;
    if let Some(first) = needs_key(db, drive)? {
        return Ok(first);
    }
    let from_drive = merge_from_drive(db, drive, &[BACKUP_NAME, LOCKED_NAME])?;
    let (all, key_id) = db.run(|s| Ok((s.backup()?, s.key_id()?)))?;
    let open = all.without_locked();
    let locked = all.only_locked();

    // A note that was just locked or unlocked moves from one file to the other. It is saved in its new file before it
    // leaves the old one, so stopping at any point never leaves it in neither.
    let saved = save_locked(drive, &locked, &open, key_id.as_deref())?;
    let open_uploaded = save_part(drive, &open, BACKUP_NAME)?;
    if saved.kept_unlocked {
        save_part(drive, &locked, LOCKED_NAME)?;
    }
    drive.delete_named(PREVIOUS_NAME)?;

    let locked_uploaded = saved.uploaded || saved.kept_unlocked;
    db.run(|s| {
        let tx = s.db.transaction()?;
        put(&tx, LAST_BACKUP, &all.exported_at.to_string())?;
        put(&tx, LAST_SYNC, &all.exported_at.to_string())?;
        put_locked(&tx, &locked, locked_uploaded)?;
        put_seen(&tx, &all, true)?;
        remove(&tx, AUTO_PAUSED)?;
        Ok(tx.commit()?)
    })?;
    let copy = sync_copy(drive, &all);
    Ok(DriveOutcome::BackedUp {
        copy_failed: copy.is_err(),
        locked_same: !locked.notes.is_empty() && !locked_uploaded,
        up_to_date: from_drive.is_none() && !open_uploaded && !locked_uploaded && copy == Ok(false),
        from_drive,
    })
}

/// Saves the locked notes and leaves the other notes in Drive alone. Copies from before a note was locked are taken
/// out of the main file and My Drive, so it doesn't stay readable there.
pub fn back_up_locked(db: &impl Db, drive: &impl Drive) -> Outcome<DriveOutcome> {
    upload_pending_key_file(db, drive)?;
    if let Some(first) = needs_key(db, drive)? {
        return Ok(first);
    }
    let from_drive = merge_from_drive(db, drive, &[LOCKED_NAME])?;
    let (all, key_id) = db.run(|s| Ok((s.backup()?, s.key_id()?)))?;
    let locked = all.only_locked();
    let uploaded = save_locked(drive, &locked, &all.without_locked(), key_id.as_deref())?.uploaded;
    let uids: HashSet<String> = locked.notes.iter().map(|n| n.uid.clone()).collect();
    let main = read_part(drive, BACKUP_NAME)?.filter(|m| m.notes.iter().any(|n| uids.contains(&n.uid)));
    if let Some(main) = &main {
        let rest: Vec<_> = main.notes.iter().filter(|n| !uids.contains(&n.uid)).cloned().collect();
        let vault_key_id = main.vault_key_id.clone().filter(|_| rest.iter().any(|n| n.locked));
        drive.replace(BACKUP_NAME, &Backup { vault_key_id, notes: rest, ..main.clone() }.encode()?, GZIP)?;
    }
    drive.delete_named(PREVIOUS_NAME)?;
    let in_my_drive = remove_locked(drive, &uids)?;
    db.run(|s| {
        let tx = s.db.transaction()?;
        put_locked(&tx, &locked, uploaded)?;
        put_seen(&tx, &locked, false)?;
        Ok(tx.commit()?)
    })?;
    Ok(DriveOutcome::LockedBackedUp { up_to_date: from_drive.is_none() && !uploaded && main.is_none() && !in_my_drive })
}

pub fn restore(db: &impl Db, drive: &impl Drive, mode: RestoreMode) -> Outcome<DriveOutcome> {
    upload_pending_key_file(db, drive)?;
    let read = |name: &str| -> Outcome<Option<Backup>> { Ok(drive.read(name)?.map(|bytes| Backup::decode(&bytes)).transpose()?) };
    let (main, locked) = (read(BACKUP_NAME)?, read(LOCKED_NAME)?);
    let has_main = main.is_some();
    let backup = match (main, locked.clone()) {
        (Some(main), Some(locked)) => main.joined_with(locked),
        (Some(one), None) | (None, Some(one)) => one,
        (None, None) => return Ok(DriveOutcome::NoBackup),
    };
    if let Some(needed) = backup.vault_key_id.clone().filter(|_| backup.has_locked()) {
        if db.run(|s| s.key_id())?.as_ref() != Some(&needed) {
            let Some(remote) = read_key_file(drive)? else { return Ok(DriveOutcome::KeyMissing) };
            if KeyFile::parse(&remote)?.key_id()? != needed {
                return Ok(DriveOutcome::KeyMissing);
            }
            return Ok(DriveOutcome::NeedsKeyFromDrive { key_file: remote });
        }
    }
    db.run(|s| {
        let last_sync = time(&s.db, LAST_SYNC)?.unwrap_or(0);
        // With only locked notes backed up, replacing would delete every other note here.
        let known = known_in(&s.db, &backup)?;
        let summary = s.restore_backup(backup.clone(), if has_main { mode } else { RestoreMode::Merge }, last_sync, &known)?;
        let now = s.backup()?;
        let here = now.only_locked();
        let now_at: HashMap<&str, i64> = now.notes.iter().map(|n| (n.uid.as_str(), n.changed_at)).collect();
        let at = s.now();
        let tx = s.db.transaction()?;
        if has_main {
            put(&tx, LAST_SYNC, &at.to_string())?;
        }
        let taken = Backup { notes: backup.notes.iter().filter(|n| now_at.get(n.uid.as_str()) == Some(&n.changed_at)).cloned().collect(), ..backup.clone() };
        put_seen(&tx, &taken, false)?;
        if locked.as_ref().is_some_and(|l| !here.notes.is_empty() && here.has_same_content(l)) {
            put(&tx, LOCKED_PRINT, &here.fingerprint()?)?;
        }
        tx.commit()?;
        Ok(DriveOutcome::Restored { summary })
    })
}

/// Another device's key file in Drive, if that is what is there.
fn foreign_key_file(db: &impl Db, drive: &impl Drive) -> Outcome<Option<String>> {
    upload_pending_key_file(db, drive)?;
    let Some(remote) = read_key_file(drive)? else { return Ok(None) };
    let same = db.run(|s| s.key_id())? == Some(KeyFile::parse(&remote)?.key_id()?);
    Ok((!same).then_some(remote))
}

/// Makes a new recovery key and puts the key file in Drive, replacing any earlier one for this key pair, whose
/// recovery key stops working.
pub fn create_recovery_key(db: &impl Db, drive: &impl Drive, keys: &VaultKeys) -> Outcome<NewKey> {
    if let Some(remote) = foreign_key_file(db, drive)? {
        return Ok(NewKey::NeedsKeyFromDrive(remote));
    }
    let code = new_recovery_key();
    let file = db.run(|s| s.export_key(keys, &code))?;
    // Replaced rather than rewritten, so no older version opens with the old recovery key.
    drive.replace(KEY_FILE_NAME, file.as_bytes(), JSON)?;
    Ok(NewKey::Made(code))
}

/// New keys for every locked note here and a new recovery key, for when the old one may be known to someone else. The
/// next backup replaces Drive's, which until then is still sealed for the old pair. `device` is Windows Hello's
/// secret, when it has a copy to keep.
pub fn reset_key(db: &impl Db, drive: &impl Drive, keys: &VaultKeys, device: Option<&[u8; 32]>) -> Outcome<NewKey> {
    if let Some(remote) = foreign_key_file(db, drive)? {
        return Ok(NewKey::NeedsKeyFromDrive(remote));
    }
    let code = new_recovery_key();
    // Saved in the same step as the new keys: until it reaches Drive, the key file there is the old pair, which would
    // move this PC straight back.
    db.run(|s| s.rotate_keys(keys, device, &code, |tx, file| put(tx, PENDING_KEY_FILE, file)))?;
    // The recovery key must be shown whatever happens now; the file goes up with the next backup.
    let _ = upload_pending_key_file(db, drive);
    Ok(NewKey::Made(code))
}

/// Moves this PC onto the key pair in `key_file`; see `Store::adopt_key`.
pub fn adopt(db: &impl Db, key_file: &str, code: &str, keys: Option<&VaultKeys>, pin: Option<&str>) -> Outcome<AdoptResult> {
    db.run(|s| s.adopt_key(key_file, code, keys, pin))
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoResult {
    Done,
    /// Something that may pass by itself, such as being offline.
    Retry,
    /// It needs the person. Nothing runs by itself until a backup from Settings goes through.
    Paused,
    Skipped,
}

/// One automatic backup, the same as Back up now.
pub fn auto_backup(db: &impl Db, drive: &impl Drive) -> AutoResult {
    let paused = match back_up(db, drive) {
        Ok(DriveOutcome::BackedUp { .. }) => return AutoResult::Done,
        Ok(_) => true,
        Err(SyncError::Stopped) => return AutoResult::Skipped,
        Err(SyncError::Http(HttpError::Status { status: 401 | 403, .. })) => true,
        Err(SyncError::Store(Error::Backup(_) | Error::KeyFile(_))) => true,
        Err(_) => false,
    };
    if !paused {
        return AutoResult::Retry;
    }
    match db.run(|s| s.pause_auto_backup()) {
        Ok(()) => AutoResult::Paused,
        Err(_) => AutoResult::Skipped,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeMap;
    use std::rc::Rc;

    use super::*;
    use crate::sync::tests::{Device, FakeServer};
    use crate::vault::PinCheck;

    #[derive(Clone)]
    struct Item {
        name: String,
        parent: Option<String>,
        folder: bool,
        bytes: Vec<u8>,
        trashed: bool,
    }

    /// Google Drive, as far as the app's own files go.
    #[derive(Default)]
    pub(crate) struct FakeDrive {
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        written: RefCell<Vec<String>>,
        items: RefCell<BTreeMap<String, Item>>,
        pub(crate) writes: Cell<usize>,
        next: Cell<usize>,
        fail_reads: Cell<Option<u16>>,
        fail_replaces: Cell<bool>,
        offline: Cell<bool>,
    }

    impl FakeDrive {
        fn add(&self, name: &str, parent: Option<&str>, folder: bool, bytes: &[u8]) -> String {
            self.writes.set(self.writes.get() + 1);
            self.next.set(self.next.get() + 1);
            let id = format!("d{}", self.next.get());
            self.items.borrow_mut().insert(id.clone(), Item { name: name.into(), parent: parent.map(Into::into), folder, bytes: bytes.into(), trashed: false });
            id
        }
        fn change(&self, id: &str, f: impl FnOnce(&mut Item)) -> Http<()> {
            self.writes.set(self.writes.get() + 1);
            self.items.borrow_mut().get_mut(id).map(f).ok_or(HttpError::Status { status: 404, code: None })
        }
        /// Every file you'd see in My Drive, by path. Anything inside a trashed folder is hidden too.
        pub(crate) fn visible(&self) -> BTreeMap<String, String> {
            let items = self.items.borrow();
            let mut out = BTreeMap::new();
            'files: for item in items.values().filter(|i| !i.folder && !i.trashed) {
                let (mut path, mut parent) = (item.name.clone(), item.parent.clone());
                while let Some(id) = parent {
                    let folder = &items[&id];
                    if folder.trashed {
                        continue 'files;
                    }
                    path = format!("{}/{path}", folder.name);
                    parent = folder.parent.clone();
                }
                out.insert(path, String::from_utf8(item.bytes.clone()).unwrap());
            }
            out
        }
        fn names(&self, test: impl Fn(&Item) -> bool) -> Vec<String> {
            let mut out: Vec<_> = self.items.borrow().values().filter(|i| test(i)).map(|i| i.name.clone()).collect();
            out.sort();
            out
        }
        pub(crate) fn folder_names(&self) -> Vec<String> {
            self.names(|i| i.folder)
        }
        pub(crate) fn trashed_names(&self) -> Vec<String> {
            self.names(|i| i.trashed)
        }
        pub(crate) fn has_item(&self, name: &str) -> bool {
            !self.names(|i| i.name == name).is_empty()
        }
        pub(crate) fn item_count(&self) -> usize {
            self.items.borrow().len()
        }
        pub(crate) fn trash_named(&self, name: &str) {
            self.items.borrow_mut().values_mut().filter(|i| i.name == name).for_each(|i| i.trashed = true);
        }
        pub(crate) fn trash_root(&self) {
            self.items.borrow_mut().values_mut().filter(|i| i.parent.is_none()).for_each(|i| i.trashed = true);
        }
        pub(crate) fn erase_named(&self, name: &str) {
            self.items.borrow_mut().retain(|_, i| i.name != name);
        }
        fn part(&self, name: &str) -> Backup {
            Backup::decode(&self.files.borrow()[name]).unwrap()
        }
        fn bodies(&self) -> Vec<String> {
            let mut out: Vec<_> = self.part(BACKUP_NAME).notes.into_iter().map(|n| n.body).collect();
            out.sort();
            out
        }
        fn has(&self, name: &str) -> bool {
            self.files.borrow().contains_key(name)
        }
        fn key_id(&self) -> Option<String> {
            let text = String::from_utf8(self.files.borrow()[KEY_FILE_NAME].clone()).unwrap();
            Some(KeyFile::parse(&text).unwrap().key_id().unwrap())
        }
    }

    impl Drive for FakeDrive {
        fn read(&self, name: &str) -> Http<Option<Vec<u8>>> {
            if self.offline.get() {
                return Err(HttpError::Network("offline".into()));
            }
            if let Some(status) = self.fail_reads.get() {
                return Err(HttpError::Status { status, code: None });
            }
            Ok(self.files.borrow().get(name).cloned())
        }
        fn write(&self, name: &str, bytes: &[u8], _: &str) -> Http<()> {
            self.files.borrow_mut().insert(name.into(), bytes.into());
            self.written.borrow_mut().push(name.into());
            Ok(())
        }
        fn replace(&self, name: &str, bytes: &[u8], mime: &str) -> Http<()> {
            if self.fail_replaces.get() {
                return Err(HttpError::Status { status: 503, code: None });
            }
            self.write(name, bytes, mime)
        }
        fn delete_named(&self, name: &str) -> Http<()> {
            self.files.borrow_mut().remove(name);
            Ok(())
        }
        fn delete_older(&self, _: &str) -> Http<()> {
            Ok(())
        }
        fn is_live(&self, id: &str) -> Http<bool> {
            Ok(self.items.borrow().get(id).is_some_and(|i| !i.trashed))
        }
        fn create_folder(&self, name: &str, parent: Option<&str>) -> Http<String> {
            Ok(self.add(name, parent, true, b""))
        }
        fn create_file(&self, name: &str, parent: &str, bytes: &[u8], _: &str) -> Http<String> {
            Ok(self.add(name, Some(parent), false, bytes))
        }
        fn update_file(&self, id: &str, bytes: &[u8], _: &str) -> Http<()> {
            self.change(id, |i| i.bytes = bytes.into())
        }
        fn update_metadata(&self, id: &str, name: Option<&str>, moved: Option<(&str, &str)>) -> Http<()> {
            self.change(id, |i| {
                if let Some(name) = name {
                    i.name = name.into();
                }
                if let Some((_, to)) = moved {
                    i.parent = Some(to.into());
                }
                i.trashed = false;
            })
        }
        fn trash(&self, id: &str) -> Http<()> {
            self.change(id, |i| i.trashed = true).or(Ok(()))
        }
        fn delete(&self, id: &str) -> Http<()> {
            self.writes.set(self.writes.get() + 1);
            self.items.borrow_mut().remove(id);
            Ok(())
        }
    }

    /// A PC whose vault already has the PIN 1234, or a fresh one without.
    pub(crate) struct Pc {
        pub(crate) device: Device,
    }

    impl Pc {
        pub(crate) fn new() -> Pc {
            Pc { device: Device::new(&Rc::new(FakeServer::default()), 1_000) }
        }
        fn without_vault() -> Pc {
            let pc = Pc::new();
            pc.device.with(|s| {
                s.close_vault();
                Ok(s.db.execute("DELETE FROM vault", [])?)
            });
            pc
        }
        fn keys(&self) -> VaultKeys {
            self.device.with(|s| {
                if s.vault_keys().is_none() {
                    assert_eq!(s.unlock_with_pin("1234")?, PinCheck::Right);
                }
                Ok(s.vault_keys().unwrap())
            })
        }
        fn lock_new(&self, body: &str) -> i64 {
            let id = self.device.add(body);
            self.device.with(|s| s.lock_note(id));
            id
        }
        fn locked_bodies(&self) -> Vec<String> {
            let mut out: Vec<_> = self.device.with(|s| s.locked_notes()).into_iter().map(|n| n.body).collect();
            out.sort();
            out
        }
        fn bodies(&self) -> Vec<String> {
            let mut out: Vec<_> = self.device.with(|s| s.snapshot()).notes.into_iter().map(|n| n.body).collect();
            out.sort();
            out
        }
        fn back_up(&self, d: &FakeDrive) -> DriveOutcome {
            back_up(&self.device.db, d).unwrap()
        }
        fn back_up_locked(&self, d: &FakeDrive) -> DriveOutcome {
            back_up_locked(&self.device.db, d).unwrap()
        }
        fn restore(&self, d: &FakeDrive, mode: RestoreMode) -> DriveOutcome {
            restore(&self.device.db, d, mode).unwrap()
        }
        fn new_code(&self, d: &FakeDrive) -> String {
            match create_recovery_key(&self.device.db, d, &self.keys()).unwrap() {
                NewKey::Made(code) => code,
                other => panic!("{other:?}"),
            }
        }
        fn reset(&self, d: &FakeDrive) -> String {
            match reset_key(&self.device.db, d, &self.keys(), None).unwrap() {
                NewKey::Made(code) => code,
                other => panic!("{other:?}"),
            }
        }
        fn adopt(&self, file: &str, code: &str, keys: Option<&VaultKeys>, pin: Option<&str>) -> AdoptResult {
            adopt(&self.device.db, file, code, keys, pin).unwrap()
        }
        fn key_id(&self) -> Option<String> {
            self.device.with(|s| s.key_id())
        }
        fn status(&self) -> DriveStatus {
            self.device.with(|s| s.drive_status())
        }
    }

    fn file_of(outcome: DriveOutcome) -> String {
        match outcome {
            DriveOutcome::NeedsKeyFromDrive { key_file } => key_file,
            other => panic!("{other:?}"),
        }
    }

    fn merged(outcome: &DriveOutcome) -> Option<RestoreSummary> {
        match outcome {
            DriveOutcome::BackedUp { from_drive, .. } => *from_drive,
            other => panic!("{other:?}"),
        }
    }

    fn is_up_to_date(outcome: &DriveOutcome) -> bool {
        matches!(outcome, DriveOutcome::BackedUp { up_to_date: true, .. } | DriveOutcome::LockedBackedUp { up_to_date: true })
    }

    /// A PC with a locked note, backed up along with a recovery key, which is returned.
    fn backed_up(drive: &FakeDrive) -> (Pc, String) {
        let a = Pc::new();
        a.lock_new("A secret\nsunflower");
        a.device.add("Groceries");
        assert_eq!(a.back_up(drive), DriveOutcome::NeedsRecoveryKey);
        let code = a.new_code(drive);
        assert!(matches!(a.back_up(drive), DriveOutcome::BackedUp { .. }));
        (a, code)
    }

    #[test]
    fn locked_notes_leave_still_sealed() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        assert!(!drive.part(BACKUP_NAME).has_locked());
        let locked = drive.part(LOCKED_NAME);
        assert!(locked.notes[0].body.starts_with("sealed1:") && !locked.notes[0].body.contains("sunflower"));
        assert_eq!(locked.vault_key_id, a.key_id());
    }

    #[test]
    fn a_new_pc_opens_them_with_the_recovery_key_only() {
        let drive = FakeDrive::default();
        let (_, code) = backed_up(&drive);
        let b = Pc::without_vault();
        let file = file_of(b.restore(&drive, RestoreMode::Merge));
        assert_eq!(b.adopt(&file, &new_recovery_key(), None, Some("5678")), AdoptResult::WrongKey);
        assert!(!b.device.with(|s| s.vault_exists()));
        assert!(adopt(&b.device.db, &file, &code, None, None).is_err());

        assert_eq!(b.adopt(&file, &code.to_lowercase(), None, Some("5678")), AdoptResult::Done);
        assert!(matches!(b.restore(&drive, RestoreMode::Merge), DriveOutcome::Restored { .. }));
        b.device.with(|s| {
            s.close_vault();
            assert_eq!(s.unlock_with_pin("5678")?, PinCheck::Right);
            Ok(())
        });
        assert_eq!((b.locked_bodies(), b.bodies()), (vec!["A secret\nsunflower".to_owned()], vec!["Groceries".to_owned()]));
    }

    #[test]
    fn a_pc_with_its_own_locked_notes_moves_them_to_the_shared_key() {
        let drive = FakeDrive::default();
        let (a, code) = backed_up(&drive);
        let b = Pc::new();
        b.lock_new("B secret");
        let keys = b.keys();
        b.device.with(|s| {
            s.close_vault();
            Ok(())
        });
        let file = file_of(b.restore(&drive, RestoreMode::Merge));
        assert_eq!(b.adopt(&file, &code, None, None), AdoptResult::VaultClosed);
        assert_eq!(b.adopt(&file, &code, Some(&keys), None), AdoptResult::Done);
        assert!(matches!(b.restore(&drive, RestoreMode::Merge), DriveOutcome::Restored { .. }));
        assert_eq!(b.key_id(), a.key_id());
        b.keys();
        assert_eq!(b.locked_bodies(), ["A secret\nsunflower", "B secret"]);
        assert!(matches!(b.back_up(&drive), DriveOutcome::BackedUp { .. }));
    }

    #[test]
    fn another_devices_key_in_drive_is_never_replaced() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        let b = Pc::new();
        b.lock_new("B secret");
        assert!(matches!(b.back_up(&drive), DriveOutcome::NeedsKeyFromDrive { .. }));
        assert!(matches!(create_recovery_key(&b.device.db, &drive, &b.keys()).unwrap(), NewKey::NeedsKeyFromDrive(_)));
        assert!(matches!(reset_key(&b.device.db, &drive, &b.keys(), None).unwrap(), NewKey::NeedsKeyFromDrive(_)));
        assert_eq!(drive.key_id(), a.key_id());
    }

    #[test]
    fn resetting_the_key_locks_out_the_old_recovery_key() {
        let drive = FakeDrive::default();
        let (a, old_code) = backed_up(&drive);
        let old_id = a.key_id();
        let before = drive.part(LOCKED_NAME).notes[0].clone();
        a.device.at(5_000);
        let code = a.reset(&drive);
        a.back_up(&drive);
        let after = drive.part(LOCKED_NAME);
        assert!(a.key_id() != old_id && drive.key_id() == a.key_id() && after.vault_key_id == a.key_id());
        assert!(after.notes[0].body != before.body && after.notes[0].changed_at == 5_000 && after.notes[0].updated_at == before.updated_at);
        a.device.with(|s| {
            s.close_vault();
            assert_eq!(s.unlock_with_pin("1234")?, PinCheck::Right);
            Ok(())
        });
        assert_eq!(a.locked_bodies(), ["A secret\nsunflower"]);

        let b = Pc::without_vault();
        let file = file_of(b.restore(&drive, RestoreMode::Merge));
        assert_eq!(b.adopt(&file, &old_code, None, Some("5678")), AdoptResult::WrongKey);
        assert_eq!(b.adopt(&file, &code, None, Some("5678")), AdoptResult::Done);
    }

    #[test]
    fn a_reset_keeps_windows_hello_working_or_drops_its_copy() {
        let (hello, drive) = ([7u8; 32], FakeDrive::default());
        let a = Pc::new();
        a.lock_new("Secret");
        a.device.with(|s| s.add_device_copy(&hello));
        reset_key(&a.device.db, &drive, &a.keys(), Some(&hello)).unwrap();
        assert!(a.device.with(|s| s.unlock_with_device(&hello)));
        assert_eq!(a.locked_bodies(), ["Secret"]);

        // Opened by Windows Hello, with no PIN: its secret is still at hand.
        assert!(a.device.with(|s| s.remove_pin()));
        reset_key(&a.device.db, &drive, &a.device.with(|s| Ok(s.vault_keys().unwrap())), None).unwrap();
        assert!(a.device.with(|s| s.unlock_with_device(&hello)));
        assert_eq!(a.locked_bodies(), ["Secret"]);

        let b = Pc::new();
        b.lock_new("Secret");
        b.device.with(|s| s.add_device_copy(&hello));
        reset_key(&b.device.db, &FakeDrive::default(), &b.keys(), None).unwrap();
        assert!(!b.device.with(|s| s.vault_status()).has_device_copy);
        assert_eq!(b.locked_bodies(), ["Secret"]);
    }

    #[test]
    fn a_device_still_on_the_old_key_moves_to_the_new_one() {
        let drive = FakeDrive::default();
        let (a, old_code) = backed_up(&drive);
        let b = Pc::new();
        b.lock_new("B secret");
        let file = file_of(b.back_up(&drive));
        b.adopt(&file, &old_code, Some(&b.keys()), None);
        b.restore(&drive, RestoreMode::Merge);
        let code = a.reset(&drive);
        a.back_up(&drive);
        let file = file_of(b.back_up(&drive));
        assert_eq!(b.adopt(&file, &code, Some(&b.keys()), None), AdoptResult::Done);
        assert_eq!(b.key_id(), a.key_id());
        assert_eq!(b.locked_bodies(), ["A secret\nsunflower", "B secret"]);
    }

    #[test]
    fn a_reset_key_file_that_failed_to_upload_goes_up_with_the_next_backup() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        let old = drive.key_id();
        drive.fail_replaces.set(true);
        a.reset(&drive);
        assert_eq!(drive.key_id(), old);
        drive.fail_replaces.set(false);
        a.device.with(|s| s.sign_out());
        assert!(matches!(a.back_up(&drive), DriveOutcome::BackedUp { .. }));
        assert_eq!(drive.key_id(), a.key_id());
    }

    #[test]
    fn a_changed_key_file_is_refused() {
        let drive = FakeDrive::default();
        let (_, code) = backed_up(&drive);
        let other = FakeDrive::default();
        let (stranger, _) = backed_up(&other);
        let public = |d: &FakeDrive| KeyFile::parse(&String::from_utf8(d.files.borrow()[KEY_FILE_NAME].clone()).unwrap()).unwrap().public_key;
        let swapped = String::from_utf8(drive.files.borrow()[KEY_FILE_NAME].clone()).unwrap().replace(&public(&drive), &public(&other));
        let b = Pc::without_vault();
        assert_eq!(b.adopt(&swapped, &code, None, Some("5678")), AdoptResult::WrongKey);

        // Made whole again by someone who knows the recovery key, but with a public key that isn't the private one's.
        let der = KeyFile::parse(&String::from_utf8(drive.files.borrow()[KEY_FILE_NAME].clone()).unwrap()).unwrap().open(&code).unwrap().unwrap();
        let mismatched = crate::recovery::create_key_file(&public(&other), &der, &code).unwrap();
        assert!(matches!(adopt(&b.device.db, &mismatched, &code, None, Some("5678")), Err(SyncError::Store(Error::KeyFile(_)))));
        assert!(!b.device.with(|s| s.vault_exists()));
        drop(stranger);
    }

    #[test]
    fn an_old_format_key_file_is_replaced_by_a_new_recovery_key() {
        let drive = FakeDrive::default();
        drive.write(KEY_FILE_NAME, br#"{"format":1,"publicKey":"x"}"#, JSON).unwrap();
        let a = Pc::new();
        a.lock_new("Secret");
        assert_eq!(a.back_up(&drive), DriveOutcome::NeedsRecoveryKey);
        a.new_code(&drive);
        assert_eq!(drive.key_id(), a.key_id());
    }

    #[test]
    fn nothing_is_uploaded_twice_and_a_missing_file_goes_up_again() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        drive.written.borrow_mut().clear();
        drive.writes.set(0);
        assert!(is_up_to_date(&a.back_up(&drive)) && is_up_to_date(&a.back_up_locked(&drive)));
        assert!(drive.written.borrow().is_empty() && drive.writes.get() == 0);

        drive.delete_named(LOCKED_NAME).unwrap();
        assert!(!is_up_to_date(&a.back_up(&drive)));
        assert_eq!(*drive.written.borrow(), [LOCKED_NAME]);
    }

    #[test]
    fn a_backup_leaves_no_older_copy_behind() {
        let drive = FakeDrive::default();
        drive.write(PREVIOUS_NAME, b"x", GZIP).unwrap();
        let a = Pc::new();
        a.device.add("First");
        a.back_up(&drive);
        a.device.at(2_000).add("Second");
        a.back_up(&drive);
        assert!(!drive.has(PREVIOUS_NAME) && !drive.has(LOCKED_NAME));
        assert_eq!((drive.bodies().len(), a.status().last_backup_at), (2, Some(2_000)));
    }

    #[test]
    fn locked_notes_only_leaves_the_rest_alone() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        assert_eq!(a.status().locked_changes, LockedChanges::Unchanged);
        drive.written.borrow_mut().clear();
        a.device.at(2_000).add("Not yet");
        assert_eq!(a.status().locked_changes, LockedChanges::Unchanged);
        a.lock_new("Another secret");
        assert_eq!(a.status().locked_changes, LockedChanges::Changed);
        assert!(!is_up_to_date(&a.back_up_locked(&drive)));
        assert_eq!(*drive.written.borrow(), [LOCKED_NAME]);
        let status = a.status();
        assert_eq!((status.last_backup_at, status.last_locked_backup_at, status.locked_changes), (Some(1_000), Some(2_000), LockedChanges::Unchanged));
        assert!(matches!(a.back_up(&drive), DriveOutcome::BackedUp { locked_same: true, .. }));
    }

    #[test]
    fn locked_notes_only_leaves_no_readable_copy_in_drive() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        let note = a.device.add("Soon secret");
        a.back_up(&drive);
        assert!(drive.has_item("Soon secret.txt"));
        a.device.at(2_000).with(|s| s.lock_note(note));
        a.device.add("Not yet");
        a.back_up_locked(&drive);
        assert_eq!(drive.bodies(), ["Groceries"]);
        assert!(!drive.has_item("Soon secret.txt") && drive.has_item("Groceries.txt"));
        assert_eq!(drive.part(LOCKED_NAME).notes.len(), 2);
    }

    #[test]
    fn nothing_sealed_for_a_reset_key_stays_in_drive() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        a.device.at(2_000);
        a.keys();
        for note in a.device.with(|s| s.locked_notes()) {
            a.device.with(|s| s.unlock_note(note.id));
        }
        a.reset(&drive);
        a.back_up(&drive);
        assert!(!drive.has(LOCKED_NAME) && drive.bodies().len() == 2);
    }

    #[test]
    fn an_unlocked_note_is_always_in_one_of_the_files() {
        let drive = FakeDrive::default();
        let (a, _) = backed_up(&drive);
        let secret = a.device.with(|s| s.locked_notes())[0].id;
        a.lock_new("Stays locked");
        a.device.at(2_000).with(|s| s.unlock_note(secret));
        a.back_up_locked(&drive);
        assert_eq!(drive.part(LOCKED_NAME).notes.len(), 2);
        a.back_up(&drive);
        assert_eq!(drive.part(LOCKED_NAME).notes.len(), 1);
        assert!(drive.bodies().contains(&"A secret\nsunflower".to_owned()));
    }

    #[test]
    fn replacing_from_locked_notes_alone_keeps_the_other_notes() {
        let drive = FakeDrive::default();
        let (_, code) = backed_up(&drive);
        drive.delete_named(BACKUP_NAME).unwrap();
        let b = Pc::without_vault();
        b.device.add("Only on B");
        let file = file_of(b.restore(&drive, RestoreMode::Replace));
        b.adopt(&file, &code, None, Some("5678"));
        b.restore(&drive, RestoreMode::Replace);
        assert_eq!((b.bodies(), b.locked_bodies()), (vec!["Only on B".to_owned()], vec!["A secret\nsunflower".to_owned()]));
    }

    #[test]
    fn another_devices_locked_notes_are_left_alone_and_not_brought_in() {
        let drive = FakeDrive::default();
        let (_, _) = backed_up(&drive);
        let before = drive.files.borrow()[LOCKED_NAME].clone();
        let b = Pc::without_vault();
        b.device.add("From B");
        b.back_up(&drive);
        assert_eq!(drive.files.borrow()[LOCKED_NAME], before);
        assert!(!b.device.with(|s| s.has_locked_notes()));
        assert_eq!(b.bodies(), ["From B", "Groceries"]);
    }

    #[test]
    fn backing_up_keeps_another_devices_notes() {
        let drive = FakeDrive::default();
        let (a, b) = (Pc::new(), Pc::new());
        a.device.add("From A");
        a.back_up(&drive);
        b.device.at(2_000).add("From B");
        assert_eq!(merged(&b.back_up(&drive)).unwrap().added, 1);
        assert_eq!((drive.bodies(), b.bodies()), (vec!["From A".into(), "From B".into()], vec!["From A".into(), "From B".into()]));
        assert_eq!(merged(&b.back_up(&drive)), None);
    }

    #[test]
    fn what_was_deleted_here_for_good_stays_deleted() {
        let drive = FakeDrive::default();
        let a = Pc::new();
        let old = a.device.add("Old");
        a.device.add("Keep");
        let work = a.device.with(|s| s.create_folder("Work"));
        a.back_up(&drive);
        a.device.at(2_000).with(|s| {
            s.delete_note(old)?;
            s.delete_forever(old)?;
            s.delete_folder(work)
        });
        assert_eq!(merged(&a.back_up(&drive)), None);
        assert_eq!((a.bodies(), drive.bodies()), (vec!["Keep".into()], vec!["Keep".into()]));
        assert_eq!((a.device.with(|s| s.snapshot()).folders.len(), drive.part(BACKUP_NAME).folders.len()), (1, 1));
    }

    #[test]
    fn signing_out_and_in_again_does_not_copy_notes_edited_since() {
        for restore in [false, true] {
            let drive = FakeDrive::default();
            let a = Pc::new();
            let note = a.device.add("Plan");
            a.device.with(|s| s.set_pinned(note, true));
            a.back_up(&drive);
            a.device.with(|s| s.sign_out());
            a.device.with(|s| s.sign_out());
            a.device.at(2_000).with(|s| s.save_note(note, "Plan v2", None, None));
            if restore {
                a.restore(&drive, RestoreMode::Merge);
            } else {
                a.back_up(&drive);
            }
            assert_eq!(a.bodies(), ["Plan v2"]);
        }
    }

    #[test]
    fn signing_out_keeps_only_which_versions_were_shared() {
        let drive = FakeDrive::default();
        let a = Pc::new();
        a.device.add("Plan");
        a.back_up(&drive);
        let uid = drive.part(BACKUP_NAME).notes[0].uid.clone();
        a.device.with(|s| s.sign_out());
        let left = a.device.with(|s| Ok(s.db.prepare("SELECT key, value FROM drive")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?));
        assert_eq!(left, [(KNOWN.to_owned(), format!("{{\"{uid}\":1000}}"))]);
    }

    #[test]
    fn this_pcs_own_uploads_are_not_taken_for_changes() {
        let drive = FakeDrive::default();
        let a = Pc::new();
        let note = a.device.add("Soon secret");
        a.new_code(&drive);
        a.back_up(&drive);
        a.device.at(2_000).with(|s| s.lock_note(note));
        a.back_up_locked(&drive);
        a.device.at(3_000).with(|s| s.unlock_note(note));
        assert_eq!(merged(&a.back_up(&drive)), None);
        assert_eq!((a.bodies(), a.locked_bodies()), (vec!["Soon secret".to_owned()], vec![]));
    }

    #[test]
    fn restoring_says_when_there_is_nothing_or_it_cannot_be_read() {
        let drive = FakeDrive::default();
        let a = Pc::new();
        assert_eq!(a.restore(&drive, RestoreMode::Merge), DriveOutcome::NoBackup);
        drive.write(BACKUP_NAME, b"broken", GZIP).unwrap();
        assert!(matches!(restore(&a.device.db, &drive, RestoreMode::Merge), Err(SyncError::Store(Error::Backup(_)))));
        let (_, _) = backed_up(&drive);
        drive.delete_named(KEY_FILE_NAME).unwrap();
        assert_eq!(a.restore(&drive, RestoreMode::Merge), DriveOutcome::KeyMissing);
    }

    #[test]
    fn automatic_backup_pauses_when_it_needs_the_person_and_tries_again_when_offline() {
        let drive = FakeDrive::default();
        let a = Pc::new();
        a.device.add("Daily");
        drive.offline.set(true);
        assert_eq!((auto_backup(&a.device.db, &drive), a.status().auto_paused), (AutoResult::Retry, false));
        drive.offline.set(false);
        drive.fail_reads.set(Some(401));
        assert_eq!((auto_backup(&a.device.db, &drive), a.status().auto_paused), (AutoResult::Paused, true));
        drive.fail_reads.set(None);
        assert_eq!((auto_backup(&a.device.db, &drive), a.status().auto_paused), (AutoResult::Done, false));
        assert_eq!(drive.bodies(), ["Daily"]);

        a.lock_new("Secret");
        assert_eq!(auto_backup(&a.device.db, &drive), AutoResult::Paused);
        assert!(!drive.has(LOCKED_NAME));
        a.device.with(|s| s.sign_out());
        assert_eq!(a.status(), DriveStatus { last_backup_at: None, last_locked_backup_at: None, auto_paused: false, locked_changes: LockedChanges::Changed });
    }

    #[test]
    fn a_failed_readable_copy_does_not_fail_the_backup() {
        struct NoTree(FakeDrive);
        impl Drive for NoTree {
            fn read(&self, n: &str) -> Http<Option<Vec<u8>>> { self.0.read(n) }
            fn write(&self, n: &str, b: &[u8], m: &str) -> Http<()> { self.0.write(n, b, m) }
            fn replace(&self, n: &str, b: &[u8], m: &str) -> Http<()> { self.0.replace(n, b, m) }
            fn delete_named(&self, n: &str) -> Http<()> { self.0.delete_named(n) }
            fn delete_older(&self, n: &str) -> Http<()> { self.0.delete_older(n) }
            fn is_live(&self, i: &str) -> Http<bool> { self.0.is_live(i) }
            fn create_folder(&self, _: &str, _: Option<&str>) -> Http<String> { Err(HttpError::Network("gone".into())) }
            fn create_file(&self, _: &str, _: &str, _: &[u8], _: &str) -> Http<String> { unreachable!() }
            fn update_file(&self, _: &str, _: &[u8], _: &str) -> Http<()> { unreachable!() }
            fn update_metadata(&self, _: &str, _: Option<&str>, _: Option<(&str, &str)>) -> Http<()> { unreachable!() }
            fn trash(&self, _: &str) -> Http<()> { unreachable!() }
            fn delete(&self, _: &str) -> Http<()> { unreachable!() }
        }
        let a = Pc::new();
        a.device.add("Plan");
        let drive = NoTree(FakeDrive::default());
        assert!(matches!(back_up(&a.device.db, &drive).unwrap(), DriveOutcome::BackedUp { copy_failed: true, up_to_date: false, .. }));
        assert_eq!(drive.0.bodies(), ["Plan"]);
        assert_eq!(a.status().last_backup_at, Some(1_000));
    }
}
