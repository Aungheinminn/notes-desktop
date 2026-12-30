//! Syncs normal notes, folders, labels and account settings with the Notenest server, as the Android app's
//! ServerSync.kt does. Each sync first pulls what changed since the stored cursor and merges it, then sends what
//! changed here in batches, and only then stores the new cursor. Priority notes go before the others, so they are the
//! ones saved when the server runs out of space part way. Locked notes never go: locking a note the server has sends
//! its deletion instead.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};

use crate::account::{HttpError, Server};
use crate::merge::{labels_of, named_rows, note_rows, restore, IncomingName, IncomingNote, Named, RestoreMode};
use crate::store::{Error, Result, Store, DEFAULT_FOLDER_ID, SYNCED_CHANGED_AT, SYNCED_SETTINGS};

pub(crate) const DEFAULT_FOLDER_UID: &str = "default";
const FOLDER: &str = "folder";
const LABEL: &str = "label";
const NOTE: &str = "note";
/// Only kept on this PC: the version of a note being sent, in case the server stores it but its answer is lost.
const NOTE_SENDING: &str = "note-sending";

/// The server takes up to 4 MB a request; staying near half leaves room for slow connections.
const MAX_BATCH_BYTES: usize = 2_000_000;
const MAX_BATCH_ITEMS: usize = 1000;
/// Bigger than the server accepts in one request, even alone, so it is left on this PC.
const MAX_ITEM_BYTES: usize = 3_900_000;

/// Settings another version of the app synced and this one doesn't know. They go back with the ones it does, rather
/// than being erased for every device.
const UNKNOWN_SYNCED: &str = "unknownSynced";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncName {
    pub uid: String,
    pub name: String,
    pub changed_at: i64,
}

fn folder_uid<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.filter(|uid| !uid.is_empty()).unwrap_or_else(|| DEFAULT_FOLDER_UID.into()))
}

fn default_folder_uid() -> String {
    DEFAULT_FOLDER_UID.into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncNote {
    pub uid: String,
    #[serde(default = "default_folder_uid", deserialize_with = "folder_uid")]
    pub folder_uid: String,
    pub body: String,
    #[serde(default)]
    pub doc: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub color: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub changed_at: i64,
    /// Set for a note in Recently Deleted.
    #[serde(default)]
    pub deleted_at: Option<i64>,
    #[serde(default)]
    pub label_uids: Vec<String>,
    /// None only when the server doesn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<bool>,
    /// None only when the server doesn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<i64>,
}

/// Something deleted for good.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncDeleted {
    pub kind: String,
    pub uid: String,
    pub deleted_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncSettings {
    pub values: Map<String, Value>,
    pub changed_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SyncRequest {
    pub since: i64,
    pub folders: Vec<SyncName>,
    pub labels: Vec<SyncName>,
    pub notes: Vec<SyncNote>,
    pub deleted: Vec<SyncDeleted>,
    pub settings: Option<SyncSettings>,
}

impl SyncRequest {
    fn count(&self) -> usize {
        self.folders.len() + self.labels.len() + self.notes.len() + self.deleted.len()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct SyncResponse {
    pub cursor: i64,
    pub more: bool,
    #[serde(default)]
    pub folders: Vec<SyncName>,
    #[serde(default)]
    pub labels: Vec<SyncName>,
    #[serde(default)]
    pub notes: Vec<SyncNote>,
    #[serde(default)]
    pub deleted: Vec<SyncDeleted>,
    #[serde(default)]
    pub settings: Option<SyncSettings>,
}

/// `next` read after `first`, as one page. An item in both keeps its later copy.
fn joined<T>(first: Vec<T>, next: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
    let mut seen = HashSet::new();
    next.into_iter().chain(first).filter(|item| seen.insert(key(item))).collect()
}

impl SyncResponse {
    fn followed_by(self, next: SyncResponse) -> SyncResponse {
        SyncResponse {
            cursor: next.cursor,
            more: next.more,
            folders: joined(self.folders, next.folders, |f| f.uid.clone()),
            labels: joined(self.labels, next.labels, |l| l.uid.clone()),
            notes: joined(self.notes, next.notes, |n| n.uid.clone()),
            deleted: joined(self.deleted, next.deleted, |d| format!("{}:{}", d.kind, d.uid)),
            settings: next.settings.or(self.settings),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Http(#[from] HttpError),
    #[error(transparent)]
    Store(#[from] Error),
    /// Signed out, or switched off, while it was running.
    #[error("sync was stopped")]
    Stopped,
}

/// The store, borrowed one step at a time so notes keep saving while a sync waits for the network.
pub trait Db {
    fn run<T>(&self, step: impl FnOnce(&mut Store) -> Result<T>) -> std::result::Result<T, SyncError>;
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncInfo {
    pub last_sync_at: Option<i64>,
    /// Whether anything here has changed that the server doesn't have.
    pub has_changes: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Meta {
    cursor: i64,
    /// When the last complete sync started.
    last_sync_at: i64,
    /// The version of the account settings the server has.
    settings_at: i64,
    user_id: Option<String>,
}

fn meta(db: &Connection) -> Result<Option<Meta>> {
    let read = |r: &rusqlite::Row| Ok(Meta { cursor: r.get(0)?, last_sync_at: r.get(1)?, settings_at: r.get(2)?, user_id: r.get(3)? });
    Ok(db.query_row("SELECT cursor, lastSyncAt, settingsAt, userId FROM sync_meta WHERE id = 0", [], read).optional()?)
}

fn put_meta(db: &Connection, m: &Meta) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO sync_meta (id, cursor, lastSyncAt, settingsAt, userId) VALUES (0, ?1, ?2, ?3, ?4)",
        params![m.cursor, m.last_sync_at, m.settings_at, m.user_id],
    )?;
    Ok(())
}

/// By kind, then uid: the version the server last had.
fn synced(db: &Connection) -> Result<HashMap<String, HashMap<String, i64>>> {
    let mut out: HashMap<String, HashMap<String, i64>> = [FOLDER, LABEL, NOTE, NOTE_SENDING].map(|k| (k.to_owned(), HashMap::new())).into();
    let mut stmt = db.prepare("SELECT kind, uid, changedAt FROM synced")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))? {
        let (kind, uid, at) = row?;
        out.entry(kind).or_default().insert(uid, at);
    }
    Ok(out)
}

fn put_synced(db: &Connection, kind: &str, uid: &str, at: i64) -> Result<()> {
    db.execute("INSERT OR REPLACE INTO synced (kind, uid, changedAt) VALUES (?1, ?2, ?3)", params![kind, uid, at])?;
    Ok(())
}

fn drop_synced(db: &Connection, kind: &str, uid: &str) -> Result<()> {
    db.execute("DELETE FROM synced WHERE kind = ?1 AND uid = ?2", [kind, uid])?;
    Ok(())
}

/// The server turns down a request with a NUL character anywhere, which would stop every sync after it.
fn without_nul(text: String) -> String {
    if text.contains('\0') { text.replace('\0', "") } else { text }
}

fn default_setting(key: &str) -> Value {
    match key {
        "theme" | "language" => json!("SYSTEM"),
        "sort" => json!("EDITED"),
        "textSize" => json!("MEDIUM"),
        "groupByDate" | "noteColors" => json!(true),
        _ => json!(false),
    }
}

/// Whether this version can use `value`; one it can't would otherwise leave the setting broken here.
fn is_known_value(key: &str, value: &Value) -> bool {
    let choices: &[&str] = match key {
        "theme" => &["SYSTEM", "LIGHT", "DARK"],
        "language" => &["SYSTEM", "ENGLISH", "BURMESE"],
        "sort" => &["EDITED", "CREATED", "TITLE"],
        "textSize" => &["SMALL", "MEDIUM", "LARGE"],
        _ => return value.is_boolean(),
    };
    value.as_str().is_some_and(|v| choices.contains(&v))
}

impl Store {
    pub(crate) fn synced_changed_at(&self) -> Result<i64> {
        Ok(self.settings()?.get(SYNCED_CHANGED_AT).and_then(Value::as_i64).unwrap_or(0))
    }

    fn synced_values(&self) -> Result<Map<String, Value>> {
        let settings = self.settings()?;
        let mut out = settings.get(UNKNOWN_SYNCED).and_then(Value::as_object).cloned().unwrap_or_default();
        for key in SYNCED_SETTINGS {
            out.insert(key.into(), settings.get(key).cloned().unwrap_or_else(|| default_setting(key)));
        }
        Ok(out)
    }

    fn apply_settings(&mut self, incoming: &SyncSettings) -> Result<()> {
        let tx = self.db.transaction()?;
        let put = |key: &str, value: &Value| {
            tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![key, value.to_string()])
        };
        let mut unknown = Map::new();
        for (key, value) in &incoming.values {
            if !SYNCED_SETTINGS.contains(&key.as_str()) {
                if value.is_string() || value.is_boolean() {
                    unknown.insert(key.clone(), value.clone());
                }
            } else if is_known_value(key, value) {
                put(key, value)?;
            }
        }
        put(UNKNOWN_SYNCED, &Value::Object(unknown))?;
        put(SYNCED_CHANGED_AT, &json!(incoming.changed_at))?;
        Ok(tx.commit()?)
    }

    pub fn sync_info(&self) -> Result<SyncInfo> {
        let changes: bool = self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes n WHERE n.locked = 0
                            AND n.changedAt IS NOT (SELECT s.changedAt FROM synced s WHERE s.kind = 'note' AND s.uid = n.uid))
                 OR EXISTS(SELECT 1 FROM notes n JOIN synced s ON s.kind = 'note' AND s.uid = n.uid WHERE n.locked = 1)
                 OR EXISTS(SELECT 1 FROM folders f
                            WHERE f.changedAt IS NOT (SELECT s.changedAt FROM synced s WHERE s.kind = 'folder' AND s.uid = f.uid))
                 OR EXISTS(SELECT 1 FROM labels l
                            WHERE l.changedAt IS NOT (SELECT s.changedAt FROM synced s WHERE s.kind = 'label' AND s.uid = l.uid))
                 OR EXISTS(SELECT 1 FROM synced s
                            WHERE (s.kind = 'note' AND s.uid NOT IN (SELECT uid FROM notes))
                               OR (s.kind = 'folder' AND s.uid NOT IN (SELECT uid FROM folders))
                               OR (s.kind = 'label' AND s.uid NOT IN (SELECT uid FROM labels)))",
            [],
            |r| r.get(0),
        )?;
        let meta = meta(&self.db)?.unwrap_or_default();
        Ok(SyncInfo {
            last_sync_at: Some(meta.last_sync_at).filter(|at| *at > 0),
            has_changes: changes || self.synced_changed_at()? > meta.settings_at,
        })
    }

    /// Makes the stored sync state `user_id`'s. Kept when it already is, so what was deleted for good while signed out
    /// still goes up; otherwise it is dropped and the next sync starts from the beginning. Notes stay either way.
    fn claim(&mut self, user_id: &str) -> Result<Meta> {
        if let Some(meta) = meta(&self.db)?.filter(|m| m.user_id.as_deref() == Some(user_id)) {
            return Ok(meta);
        }
        let fresh = Meta { user_id: Some(user_id.into()), ..Default::default() };
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM synced", [])?;
        put_meta(&tx, &fresh)?;
        tx.commit()?;
        Ok(fresh)
    }

    /// For an account deleted on the server: nothing it had is sent as a deletion later, and whoever signs in next
    /// starts from the beginning.
    pub(crate) fn forget_sync(&mut self) -> Result<()> {
        Ok(self.db.execute_batch("BEGIN; DELETE FROM synced; DELETE FROM sync_meta; COMMIT;")?)
    }

    /// Everything that differs from what the server last had, as one request to split with `batches`.
    fn pending(&mut self, settings_at: i64) -> Result<SyncRequest> {
        let settings = match self.synced_changed_at()? {
            at if at > settings_at => Some(SyncSettings { values: self.synced_values()?, changed_at: at }),
            _ => None,
        };
        let sent = synced(&self.db)?;
        let folders = named_rows(&self.db, Named::Folders)?;
        let labels = named_rows(&self.db, Named::Labels)?;
        let notes = note_rows(&self.db)?;
        let mut labels_of = labels_of(&self.db)?;

        let gone = |kind: &str, here: HashSet<&str>| -> Vec<SyncDeleted> {
            sent[kind].iter().filter(|(uid, _)| !here.contains(uid.as_str())).map(|(uid, at)| SyncDeleted { kind: kind.into(), uid: uid.clone(), deleted_at: *at }).collect()
        };
        // Deleted for good: only the version the server had goes, so a later edit from another device wins.
        let mut deleted = gone(FOLDER, folders.iter().map(|f| f.uid.as_str()).collect());
        deleted.extend(gone(LABEL, labels.iter().map(|l| l.uid.as_str()).collect()));
        deleted.extend(gone(NOTE, notes.iter().map(|n| n.uid.as_str()).collect()));
        for n in notes.iter().filter(|n| n.locked) {
            if let Some(at) = sent[NOTE].get(&n.uid) {
                deleted.push(SyncDeleted { kind: NOTE.into(), uid: n.uid.clone(), deleted_at: n.changed_at.max(*at) });
            }
        }

        let folder_uids: HashMap<i64, String> = folders.iter().map(|f| (f.id, f.uid.clone())).collect();
        let label_uids: HashMap<i64, String> = labels.iter().map(|l| (l.id, l.uid.clone())).collect();
        let changed = |kind: &str, uid: &str, at: i64| sent[kind].get(uid) != Some(&at);
        let names = |kind: &str, rows: Vec<crate::merge::NamedRow>| -> Vec<SyncName> {
            rows.into_iter().filter(|r| changed(kind, &r.uid, r.changed_at)).map(|r| SyncName { uid: r.uid, name: without_nul(r.name), changed_at: r.changed_at }).collect()
        };
        let notes = notes
            .into_iter()
            .filter(|n| !n.locked && changed(NOTE, &n.uid, n.changed_at))
            .map(|n| {
                let mut label_list: Vec<String> = labels_of.remove(&n.id).unwrap_or_default().iter().filter_map(|l| label_uids.get(l).cloned()).collect();
                label_list.sort();
                SyncNote {
                    folder_uid: folder_uids.get(&n.folder_id).cloned().unwrap_or_else(default_folder_uid),
                    uid: n.uid,
                    body: without_nul(n.body),
                    doc: n.doc.map(without_nul),
                    pinned: n.pinned,
                    color: n.color,
                    created_at: n.created_at,
                    updated_at: n.updated_at,
                    changed_at: n.changed_at,
                    deleted_at: n.deleted_at,
                    label_uids: label_list,
                    priority: Some(n.priority),
                    budget: Some(n.budget),
                }
            })
            .collect();
        Ok(SyncRequest { since: 0, folders: names(FOLDER, folders), labels: names(LABEL, labels), notes, deleted, settings })
    }

    fn record_sending(&mut self, batch: &SyncRequest) -> Result<()> {
        let tx = self.db.transaction()?;
        for n in &batch.notes {
            put_synced(&tx, NOTE_SENDING, &n.uid, n.changed_at)?;
        }
        Ok(tx.commit()?)
    }

    fn record_sent(&mut self, batch: &SyncRequest) -> Result<()> {
        let tx = self.db.transaction()?;
        for f in &batch.folders {
            put_synced(&tx, FOLDER, &f.uid, f.changed_at)?;
        }
        for l in &batch.labels {
            put_synced(&tx, LABEL, &l.uid, l.changed_at)?;
        }
        for n in &batch.notes {
            put_synced(&tx, NOTE, &n.uid, n.changed_at)?;
        }
        for d in &batch.deleted {
            drop_synced(&tx, &d.kind, &d.uid)?;
        }
        Ok(tx.commit()?)
    }

    /// Merges what the server sent. Deletions remove what hasn't changed here since; a locked note is never removed.
    /// Items deleted here for good since the server last had them are left out, unless another device changed them
    /// after. `sent_notes` are the uids sent in this run.
    fn apply_items(&mut self, response: SyncResponse, last_sync_at: i64, sent_notes: &HashSet<String>) -> Result<()> {
        let tx = self.db.transaction()?;
        for d in &response.deleted {
            apply_deleted(&tx, d)?;
        }
        let sent = synced(&tx)?;
        let local_folders = named_rows(&tx, Named::Folders)?;
        let local_labels = named_rows(&tx, Named::Labels)?;
        let local_notes: HashMap<String, _> = note_rows(&tx)?.into_iter().map(|n| (n.uid.clone(), n)).collect();
        let folders_here: HashSet<&str> = local_folders.iter().map(|f| f.uid.as_str()).collect();
        let labels_here: HashSet<&str> = local_labels.iter().map(|l| l.uid.as_str()).collect();
        let gone_here = |kind: &str, uid: &str, here: bool, at: i64| !here && sent[kind].get(uid) == Some(&at);
        let folders: Vec<_> = response.folders.into_iter().filter(|f| !gone_here(FOLDER, &f.uid, folders_here.contains(f.uid.as_str()), f.changed_at)).collect();
        let labels: Vec<_> = response.labels.into_iter().filter(|l| !gone_here(LABEL, &l.uid, labels_here.contains(l.uid.as_str()), l.changed_at)).collect();
        let notes: Vec<_> = response.notes.into_iter().filter(|n| !gone_here(NOTE, &n.uid, local_notes.contains_key(&n.uid), n.changed_at)).collect();
        if folders.is_empty() && labels.is_empty() && notes.is_empty() {
            return Ok(tx.commit()?);
        }

        let remote_folders: HashSet<&str> = folders.iter().map(|f| f.uid.as_str()).collect();
        let remote_labels: HashSet<&str> = labels.iter().map(|l| l.uid.as_str()).collect();
        let uid_of_folder: HashMap<i64, &str> = local_folders.iter().map(|f| (f.id, f.uid.as_str())).collect();
        // A folder this response doesn't name keeps the note where it is here, rather than moving it to the default.
        let place = |n: &SyncNote| -> String {
            if folders_here.contains(n.folder_uid.as_str()) || remote_folders.contains(n.folder_uid.as_str()) {
                return n.folder_uid.clone();
            }
            local_notes.get(&n.uid).and_then(|mine| uid_of_folder.get(&mine.folder_id)).map_or_else(default_folder_uid, |uid| (*uid).to_owned())
        };
        let incoming: Vec<IncomingNote> = notes
            .iter()
            .map(|n| IncomingNote {
                uid: n.uid.clone(),
                folder: place(n),
                body: n.body.clone(),
                doc: n.doc.clone(),
                created_at: n.created_at,
                updated_at: n.updated_at,
                changed_at: n.changed_at,
                pinned: n.pinned,
                color: n.color,
                locked: false,
                deleted_at: n.deleted_at,
                labels: n.label_uids.clone(),
                priority: n.priority,
                budget: n.budget,
            })
            .collect();
        let used_folders: HashSet<&str> = incoming.iter().map(|n| n.folder.as_str()).chain([DEFAULT_FOLDER_UID]).collect();
        let used_labels: HashSet<&str> = incoming.iter().flat_map(|n| n.labels.iter().map(String::as_str)).collect();
        let arriving = |l: &SyncName| IncomingName { uid: l.uid.clone(), name: l.name.clone(), changed_at: Some(l.changed_at) };
        let staying = |l: &crate::merge::NamedRow| IncomingName { uid: l.uid.clone(), name: l.name.clone(), changed_at: None };
        let merge_folders: Vec<_> = folders.iter().map(arriving)
            .chain(local_folders.iter().filter(|f| used_folders.contains(f.uid.as_str()) && !remote_folders.contains(f.uid.as_str())).map(staying))
            .collect();
        let merge_labels: Vec<_> = labels.iter().map(arriving)
            .chain(local_labels.iter().filter(|l| used_labels.contains(l.uid.as_str()) && !remote_labels.contains(l.uid.as_str())).map(staying))
            .collect();
        let keep: HashSet<String> = sent[FOLDER].keys().chain(sent[LABEL].keys()).cloned().chain([default_folder_uid()]).collect();
        // One device's copy is the version the other started from, so only one of them changed the note.
        let is_one_sided = |n: &&SyncNote| {
            let had = sent[NOTE].get(&n.uid);
            let from_here = [had, sent[NOTE_SENDING].get(&n.uid)].contains(&Some(&n.changed_at));
            local_notes.get(&n.uid).is_some_and(|mine| from_here || (had == Some(&mine.changed_at) && !sent_notes.contains(&n.uid)))
        };
        let one_sided: HashSet<String> = notes.iter().filter(is_one_sided).map(|n| n.uid.clone()).collect();
        restore(&tx, RestoreMode::Merge, &merge_folders, &merge_labels, incoming, last_sync_at, &keep, &one_sided)?;

        // An app version from before priority notes or budgets stores a note without them, which the server still has.
        // The merge skips the note, since nothing else about it differs. A budget is never taken away here: a server
        // that lost it, from before it knew budgets, looks the same as one that never had it.
        for n in &notes {
            if let (Some(mine), Some(priority)) = (local_notes.get(&n.uid), n.priority) {
                if priority != mine.priority && n.changed_at == mine.changed_at {
                    tx.execute("UPDATE notes SET priority = ?2 WHERE id = ?1", params![mine.id, priority])?;
                }
            }
            if let (Some(mine), Some(budget)) = (local_notes.get(&n.uid), n.budget) {
                if budget > 0 && budget != mine.budget && n.changed_at == mine.changed_at {
                    tx.execute("UPDATE notes SET budget = ?2 WHERE id = ?1", params![mine.id, budget])?;
                }
            }
        }

        // Only what is here now counts as had: a deleted note the merge skipped must not read as deleted here.
        for f in &folders {
            put_synced_if_here(&tx, FOLDER, "folders", &f.uid, f.changed_at)?;
        }
        for l in &labels {
            put_synced_if_here(&tx, LABEL, "labels", &l.uid, l.changed_at)?;
        }
        for n in &notes {
            put_synced_if_here(&tx, NOTE, "notes", &n.uid, n.changed_at)?;
        }
        Ok(tx.commit()?)
    }
}

fn put_synced_if_here(db: &Connection, kind: &str, table: &str, uid: &str, at: i64) -> Result<()> {
    db.execute(
        &format!("INSERT OR REPLACE INTO synced (kind, uid, changedAt) SELECT ?1, uid, ?3 FROM {table} WHERE uid = ?2"),
        params![kind, uid, at],
    )?;
    Ok(())
}

fn apply_deleted(db: &Connection, d: &SyncDeleted) -> Result<()> {
    let args = params![d.uid, d.deleted_at];
    match d.kind.as_str() {
        NOTE => {
            db.execute("DELETE FROM notes WHERE uid = ?1 AND locked = 0 AND changedAt <= ?2", args)?;
        }
        FOLDER => {
            db.execute(
                &format!("UPDATE notes SET folderId = {DEFAULT_FOLDER_ID} WHERE folderId IN (SELECT id FROM folders WHERE uid = ?1 AND changedAt <= ?2)"),
                args,
            )?;
            db.execute(&format!("DELETE FROM folders WHERE uid = ?1 AND changedAt <= ?2 AND id != {DEFAULT_FOLDER_ID}"), args)?;
        }
        LABEL => {
            db.execute("DELETE FROM labels WHERE uid = ?1 AND changedAt <= ?2", args)?;
        }
        _ => return Ok(()),
    }
    drop_synced(db, &d.kind, &d.uid)
}

/// `all` as up to three requests, the most wanted first. The server saves a request whole or not at all, so priority
/// notes can't share one with others that might not fit. Deletions go first to free space.
fn in_push_order(mut all: SyncRequest) -> Vec<SyncRequest> {
    let (priority, others) = std::mem::take(&mut all.notes).into_iter().partition(|n| n.priority == Some(true) && n.deleted_at.is_none());
    vec![all, SyncRequest { notes: priority, ..Default::default() }, SyncRequest { notes: others, ..Default::default() }]
}

fn json_size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(usize::MAX, |v| v.len())
}

/// Splits `all` into requests of at most `max_bytes` of JSON and `MAX_BATCH_ITEMS` items. The settings go with the
/// first. An item too big for any request is left out.
fn batches(all: SyncRequest, max_bytes: usize) -> Vec<SyncRequest> {
    let envelope = json_size(&SyncRequest::default()) + 32;
    let mut out = vec![SyncRequest { settings: all.settings, ..Default::default() }];
    let mut size = envelope + out[0].settings.as_ref().map_or(0, json_size);
    let mut add = |bytes: usize, put: &mut dyn FnMut(&mut SyncRequest)| {
        if bytes.saturating_add(envelope) > MAX_ITEM_BYTES {
            return;
        }
        let count = out.last().map_or(0, SyncRequest::count);
        if count > 0 && (size + bytes > max_bytes || count >= MAX_BATCH_ITEMS) {
            out.push(SyncRequest::default());
            size = envelope;
        }
        if let Some(current) = out.last_mut() {
            put(current);
        }
        size += bytes;
    };
    for f in all.folders {
        add(json_size(&f) + 1, &mut |r| r.folders.push(f.clone()));
    }
    for l in all.labels {
        add(json_size(&l) + 1, &mut |r| r.labels.push(l.clone()));
    }
    for n in all.notes {
        add(json_size(&n) + 1, &mut |r| r.notes.push(n.clone()));
    }
    for d in all.deleted {
        add(json_size(&d) + 1, &mut |r| r.deleted.push(d.clone()));
    }
    out.retain(|r| r.count() > 0 || r.settings.is_some());
    out
}

struct Run<'a, D, S> {
    db: &'a D,
    server: &'a S,
    token: &'a str,
    meta: Meta,
    /// Notes sent in this run, which the server may have turned down for a later change from another device.
    sent_notes: HashSet<String>,
}

impl<D: Db, S: Server> Run<'_, D, S> {
    fn exchange(&mut self, mut request: SyncRequest) -> std::result::Result<SyncResponse, SyncError> {
        request.since = self.meta.cursor;
        let body = serde_json::to_string(&request).map_err(Error::from)?;
        let text = self.server.sync(self.token, &body)?;
        let response: SyncResponse = serde_json::from_str(&text).map_err(|e| HttpError::Format(e.to_string()))?;
        if response.more && response.cursor <= request.since {
            return Err(HttpError::Format("the sync cursor didn't move".into()).into());
        }
        self.meta.cursor = response.cursor;
        Ok(response)
    }

    fn apply(&mut self, mut response: SyncResponse) -> std::result::Result<(), SyncError> {
        let settings = response.settings.take();
        let (last_sync_at, sent_notes) = (self.meta.last_sync_at, &self.sent_notes);
        self.db.run(|s| {
            s.apply_items(response, last_sync_at, sent_notes)?;
            match &settings {
                Some(remote) if remote.changed_at > s.synced_changed_at()? => s.apply_settings(remote),
                _ => Ok(()),
            }
        })?;
        if let Some(remote) = settings {
            self.meta.settings_at = self.meta.settings_at.max(remote.changed_at);
        }
        Ok(())
    }
}

pub(crate) fn sync(db: &impl Db, server: &impl Server, token: &str, user_id: &str) -> std::result::Result<(), SyncError> {
    sync_in_batches(db, server, token, user_id, MAX_BATCH_BYTES)
}

fn sync_in_batches(db: &impl Db, server: &impl Server, token: &str, user_id: &str, max_bytes: usize) -> std::result::Result<(), SyncError> {
    let (started_at, meta) = db.run(|s| Ok((s.now(), s.claim(user_id)?)))?;
    let mut run = Run { db, server, token, meta, sent_notes: HashSet::new() };

    let mut pulled = run.exchange(SyncRequest::default())?;
    while pulled.more {
        pulled = pulled.followed_by(run.exchange(SyncRequest::default())?);
    }
    run.apply(pulled)?;

    let mut more = false;
    let settings_at = run.meta.settings_at;
    let pending = db.run(|s| s.pending(settings_at))?;
    for batch in in_push_order(pending).into_iter().flat_map(|r| batches(r, max_bytes)) {
        db.run(|s| s.record_sending(&batch))?;
        let response = run.exchange(batch.clone())?;
        db.run(|s| s.record_sent(&batch))?;
        run.sent_notes.extend(batch.notes.iter().map(|n| n.uid.clone()));
        if let Some(settings) = &batch.settings {
            run.meta.settings_at = run.meta.settings_at.max(settings.changed_at);
        }
        more = response.more;
        run.apply(response)?;
    }
    while more {
        let response = run.exchange(SyncRequest::default())?;
        more = response.more;
        run.apply(response)?;
    }
    let done = Meta { last_sync_at: started_at, ..run.meta };
    db.run(|s| {
        s.db.execute("DELETE FROM synced WHERE kind = ?1", [NOTE_SENDING])?;
        put_meta(&s.db, &done)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    use super::*;
    use crate::account::{AuthMode, AuthSession, SyncAccess};
    use crate::store::NewNote;
    use crate::vault::tests::FakeProtect;

    /// Keeps the backend's rules: the latest change wins, deletions beat older edits, and every write moves `seq` on.
    #[derive(Default)]
    pub(crate) struct FakeServer {
        seq: Cell<i64>,
        folders: RefCell<HashMap<String, (i64, SyncName)>>,
        labels: RefCell<HashMap<String, (i64, SyncName)>>,
        notes: RefCell<HashMap<String, (i64, SyncNote)>>,
        deleted: RefCell<HashMap<(String, String), (i64, SyncDeleted)>>,
        settings: RefCell<Option<(i64, SyncSettings)>>,
        requests: RefCell<Vec<SyncRequest>>,
        bodies: RefCell<Vec<String>>,
        page: Cell<usize>,
        pub(crate) fail_next: RefCell<Option<HttpError>>,
        refuse_plain_notes: Cell<bool>,
        /// Runs once, before the next request with notes is stored, for another device to get in first.
        before_storing: RefCell<Option<Box<dyn FnOnce()>>>,
        /// Runs once, when the next request with notes is stored but not answered yet. An error loses the answer.
        after_storing: RefCell<Option<Box<dyn FnOnce() -> std::result::Result<(), HttpError>>>>,
    }

    impl FakeServer {
        fn next(&self) -> i64 {
            self.seq.set(self.seq.get() + 1);
            self.seq.get()
        }

        fn delete(&self, d: SyncDeleted) {
            let old = |at: i64| at <= d.deleted_at;
            match d.kind.as_str() {
                FOLDER => self.folders.borrow_mut().retain(|uid, (_, f)| *uid != d.uid || !old(f.changed_at)),
                LABEL => self.labels.borrow_mut().retain(|uid, (_, l)| *uid != d.uid || !old(l.changed_at)),
                _ => self.notes.borrow_mut().retain(|uid, (_, n)| *uid != d.uid || !old(n.changed_at)),
            }
            let key = (d.kind.clone(), d.uid.clone());
            if self.deleted.borrow().get(&key).is_none_or(|(_, had)| had.deleted_at < d.deleted_at) {
                let seq = self.next();
                self.deleted.borrow_mut().insert(key, (seq, d));
            }
        }

        fn takes(&self, kind: &str, uid: &str, had: Option<i64>, at: i64) -> bool {
            let key = (kind.to_owned(), uid.to_owned());
            if self.deleted.borrow().get(&key).is_some_and(|(_, d)| d.deleted_at >= at) || had.is_some_and(|had| had >= at) {
                return false;
            }
            self.deleted.borrow_mut().remove(&key);
            true
        }

        fn bodies_stored(&self) -> Vec<String> {
            let mut out: Vec<_> = self.notes.borrow().values().map(|(_, n)| n.body.clone()).collect();
            out.sort();
            out
        }

        fn kinds_deleted(&self) -> Vec<String> {
            let mut out: Vec<_> = self.deleted.borrow().keys().map(|(kind, _)| kind.clone()).collect();
            out.sort();
            out
        }
    }

    impl Server for FakeServer {
        fn authenticate(&self, _: &str, _: AuthMode) -> std::result::Result<AuthSession, HttpError> {
            unimplemented!()
        }
        fn me(&self, _: &str) -> std::result::Result<SyncAccess, HttpError> {
            Ok(SyncAccess::Approved)
        }
        fn delete_me(&self, _: &str) -> std::result::Result<(), HttpError> {
            Ok(())
        }

        fn sync(&self, _: &str, body: &str) -> std::result::Result<String, HttpError> {
            if let Some(e) = self.fail_next.borrow_mut().take() {
                return Err(e);
            }
            let request: SyncRequest = serde_json::from_str(body).unwrap();
            self.bodies.borrow_mut().push(body.into());
            self.requests.borrow_mut().push(request.clone());
            if self.refuse_plain_notes.get() && request.notes.iter().any(|n| n.priority != Some(true)) {
                return Err(HttpError::Status { status: 500, code: None });
            }
            let has_notes = !request.notes.is_empty();
            let before = if has_notes { self.before_storing.borrow_mut().take() } else { None };
            if let Some(run) = before {
                run();
            }
            for d in request.deleted {
                self.delete(d);
            }
            for (kind, items, table) in [(FOLDER, request.folders, &self.folders), (LABEL, request.labels, &self.labels)] {
                for item in items {
                    let had = table.borrow().get(&item.uid).map(|(_, i)| i.changed_at);
                    if self.takes(kind, &item.uid, had, item.changed_at) {
                        table.borrow_mut().insert(item.uid.clone(), (self.next(), item));
                    }
                }
            }
            for n in request.notes {
                let had = self.notes.borrow().get(&n.uid).map(|(_, i)| i.changed_at);
                if self.takes(NOTE, &n.uid, had, n.changed_at) {
                    self.notes.borrow_mut().insert(n.uid.clone(), (self.next(), n));
                }
            }
            if let Some(s) = request.settings {
                if self.settings.borrow().as_ref().is_none_or(|(_, had)| had.changed_at < s.changed_at) {
                    *self.settings.borrow_mut() = Some((self.next(), s));
                }
            }

            let after = if has_notes { self.after_storing.borrow_mut().take() } else { None };
            if let Some(run) = after {
                run()?;
            }
            let page = if self.page.get() == 0 { usize::MAX } else { self.page.get() };
            let mut seqs: Vec<i64> = Vec::new();
            seqs.extend(self.folders.borrow().values().map(|v| v.0));
            seqs.extend(self.labels.borrow().values().map(|v| v.0));
            seqs.extend(self.notes.borrow().values().map(|v| v.0));
            seqs.extend(self.deleted.borrow().values().map(|v| v.0));
            seqs.extend(self.settings.borrow().iter().map(|v| v.0));
            seqs.retain(|s| *s > request.since);
            seqs.sort_unstable();
            let more = seqs.len() > page;
            let cursor = seqs.iter().take(page).last().copied().unwrap_or(request.since);
            let within = |s: i64| s > request.since && s <= cursor;
            let response = SyncResponse {
                cursor,
                more,
                folders: self.folders.borrow().values().filter(|v| within(v.0)).map(|v| v.1.clone()).collect(),
                labels: self.labels.borrow().values().filter(|v| within(v.0)).map(|v| v.1.clone()).collect(),
                notes: self.notes.borrow().values().filter(|v| within(v.0)).map(|v| v.1.clone()).collect(),
                deleted: self.deleted.borrow().values().filter(|v| within(v.0)).map(|v| v.1.clone()).collect(),
                settings: self.settings.borrow().as_ref().filter(|v| within(v.0)).map(|v| v.1.clone()),
            };
            Ok(serde_json::to_string(&response).unwrap())
        }
    }

    pub(crate) struct FakeDb(pub(crate) RefCell<Store>);

    impl Db for FakeDb {
        fn run<T>(&self, step: impl FnOnce(&mut Store) -> Result<T>) -> std::result::Result<T, SyncError> {
            Ok(step(&mut self.0.borrow_mut())?)
        }
    }

    pub(crate) struct Device {
        pub(crate) db: FakeDb,
        now: Arc<AtomicI64>,
        server: Rc<FakeServer>,
        user: String,
    }

    impl Device {
        pub(crate) fn new(server: &Rc<FakeServer>, now: i64) -> Device {
            let clock = Arc::new(AtomicI64::new(now));
            let read = clock.clone();
            let mut store = Store::with(Connection::open_in_memory().unwrap(), Box::new(FakeProtect), Box::new(move || read.load(Ordering::SeqCst))).unwrap();
            store.save_pin("1234").unwrap();
            Device { db: FakeDb(RefCell::new(store)), now: clock, server: server.clone(), user: "u1".into() }
        }
        pub(crate) fn at(&self, now: i64) -> &Device {
            self.now.store(now, Ordering::SeqCst);
            self
        }
        fn sync(&self) {
            self.try_sync(MAX_BATCH_BYTES).unwrap();
        }
        fn try_sync(&self, max: usize) -> std::result::Result<(), SyncError> {
            sync_in_batches(&self.db, &*self.server, "token", &self.user, max)
        }
        pub(crate) fn with<T>(&self, f: impl FnOnce(&mut Store) -> Result<T>) -> T {
            f(&mut self.db.0.borrow_mut()).unwrap()
        }
        pub(crate) fn add(&self, body: &str) -> i64 {
            self.add_in(body, 1)
        }
        pub(crate) fn add_in(&self, body: &str, folder_id: i64) -> i64 {
            self.with(|s| s.create_note(&NewNote { folder_id, body: body.into(), ..Default::default() })).unwrap().id
        }
        fn edit(&self, id: i64, body: &str) {
            self.with(|s| s.save_note(id, body, None, None));
        }
        fn only(&self) -> i64 {
            let notes = self.with(|s| s.snapshot()).notes;
            assert_eq!(notes.len(), 1);
            notes[0].id
        }
        fn erase(&self, id: i64) {
            self.with(|s| {
                s.delete_note(id)?;
                s.delete_forever(id)
            });
        }
        fn bodies(&self) -> Vec<String> {
            let mut out: Vec<_> = self.with(|s| s.snapshot()).notes.into_iter().filter(|n| n.deleted_at.is_none()).map(|n| n.body).collect();
            out.sort();
            out
        }
        fn folders(&self) -> Vec<String> {
            self.with(|s| s.snapshot()).folders.into_iter().map(|f| f.name).collect()
        }
        fn has_changes(&self) -> bool {
            self.with(|s| s.sync_info()).has_changes
        }
        fn setting(&self, key: &str) -> Value {
            self.with(|s| s.settings())[key].clone()
        }
    }

    fn pair() -> (Rc<FakeServer>, Device, Device) {
        let server = Rc::new(FakeServer::default());
        (server.clone(), Device::new(&server, 1_000), Device::new(&server, 2_000))
    }

    #[test]
    fn notes_folders_and_labels_reach_another_device() {
        let (_, a, b) = pair();
        let work = a.with(|s| s.create_folder("Work"));
        let note = a.add_in("Plan\nDetails", work);
        let home = a.with(|s| s.create_label("Home")).unwrap();
        a.with(|s| s.set_label(note, home, true));
        a.with(|s| s.set_pinned(note, true));
        a.sync();
        b.sync();

        let got = b.with(|s| s.snapshot());
        assert_eq!((got.notes[0].body.as_str(), got.notes[0].pinned), ("Plan\nDetails", true));
        assert_eq!(b.folders(), ["Notes", "Work"]);
        assert_eq!(got.folders[1].id, got.notes[0].folder_id);
        assert_eq!((got.labels[0].name.as_str(), &got.notes[0].labels), ("Home", &vec![got.labels[0].id]));
    }

    #[test]
    fn a_note_goes_up_with_the_agreed_shape() {
        let (server, a, _) = pair();
        let id = a.add("Rich");
        a.with(|s| s.save_note(id, "Rich", Some("{\"v\":1}"), None));
        let label = a.with(|s| s.create_label("Tag")).unwrap();
        a.with(|s| s.set_label(id, label, true));
        a.sync();

        let body: Value = serde_json::from_str(server.bodies.borrow().last().unwrap()).unwrap();
        let note = &body["notes"][0];
        assert_eq!((&note["folderUid"], &note["doc"], &note["color"], &note["changedAt"]), (&json!("default"), &json!("{\"v\":1}"), &json!(0), &json!(1000)));
        assert!(note.as_object().unwrap().contains_key("deletedAt") && note["deletedAt"].is_null());
        assert_eq!(note["labelUids"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn locked_notes_are_never_sent() {
        let (server, a, _) = pair();
        let secret = a.add("Secret plans");
        a.with(|s| s.lock_note(secret));
        a.add("Shopping");
        a.sync();
        assert_eq!(server.bodies_stored(), ["Shopping"]);
        assert!(server.bodies.borrow().iter().all(|b| !b.contains("Secret") && !b.contains("sealed1")));
        assert!(server.kinds_deleted().is_empty());
    }

    #[test]
    fn locking_sends_a_deletion_and_unlocking_sends_the_note_again() {
        let (server, a, b) = pair();
        let diary = a.add("Diary");
        a.sync();
        b.sync();
        a.at(3_000).with(|s| s.lock_note(diary));
        a.sync();
        assert!(server.bodies_stored().is_empty());
        assert_eq!(server.kinds_deleted(), [NOTE]);
        assert_eq!(a.with(|s| s.locked_notes()).len(), 1);
        b.at(3_500).sync();
        assert!(b.bodies().is_empty());

        a.at(4_000).with(|s| s.unlock_note(diary));
        a.sync();
        b.at(4_500).sync();
        assert_eq!((server.bodies_stored(), b.bodies()), (vec!["Diary".into()], vec!["Diary".into()]));
    }

    #[test]
    fn what_is_deleted_for_good_goes_everywhere() {
        let (server, a, b) = pair();
        let old = a.add("Old");
        a.add("Keep");
        let trip = a.with(|s| s.create_folder("Trip"));
        let tag = a.with(|s| s.create_label("Tag")).unwrap();
        a.sync();
        b.sync();

        a.at(3_000).erase(old);
        a.with(|s| s.delete_folder(trip));
        a.with(|s| s.delete_label(tag));
        a.sync();
        assert_eq!(server.kinds_deleted(), [FOLDER, LABEL, NOTE]);
        b.at(4_000).sync();
        assert_eq!((b.bodies(), b.folders()), (vec!["Keep".to_owned()], vec!["Notes".to_owned()]));
        assert!(b.with(|s| s.snapshot()).labels.is_empty());
        a.at(5_000).sync();
        assert_eq!(a.bodies(), ["Keep"]);
        assert!(!a.has_changes());
    }

    #[test]
    fn a_deleted_note_comes_back_when_another_device_changed_it_since() {
        let (server, a, b) = pair();
        let note = a.add("Draft");
        a.sync();
        b.sync();
        b.at(3_000).edit(b.only(), "Draft, finished");
        b.sync();
        a.at(4_000).erase(note);
        a.sync();
        assert_eq!((a.bodies(), server.bodies_stored()), (vec!["Draft, finished".into()], vec!["Draft, finished".into()]));
    }

    #[test]
    fn when_both_edited_a_note_both_texts_are_kept() {
        let (_, a, b) = pair();
        let id = a.add("Note");
        a.sync();
        b.sync();
        a.at(5_000).edit(id, "Note from A");
        a.sync();
        b.at(6_000).edit(b.only(), "Note from B");
        b.sync();
        a.at(7_000).sync();
        assert_eq!(b.bodies(), ["Note from A", "Note from B"]);
        assert_eq!(a.bodies(), ["Note from A", "Note from B"]);
    }

    /// Two devices that both have the one note "Note", last synced at 2000.
    fn pair_with_one_note() -> (Rc<FakeServer>, Rc<Device>, Rc<Device>) {
        let (server, a, b) = pair();
        a.add("Note");
        a.sync();
        b.sync();
        a.at(2_000).sync();
        (server, Rc::new(a), Rc::new(b))
    }

    #[test]
    fn pinning_here_after_an_edit_there_is_one_note_with_both() {
        let (_, a, b) = pair_with_one_note();
        b.at(5_000).edit(b.only(), "Note from B");
        b.sync();
        a.at(6_000).with(|s| s.set_pinned(b_only(s), true));
        a.with(|s| s.set_priority(b_only(s), true));
        a.sync();
        b.at(7_000).sync();
        for d in [a, b] {
            let note = d.with(|s| s.note(b_only(s))).unwrap();
            assert_eq!((d.bodies(), note.pinned, note.priority, d.has_changes()), (vec!["Note from B".to_owned()], true, true, false));
        }
    }

    #[test]
    fn pinning_here_before_an_edit_there_adds_no_copy() {
        let (_, a, b) = pair_with_one_note();
        a.at(4_000).with(|s| s.set_pinned(b_only(s), true));
        b.at(5_000).edit(b.only(), "Note from B");
        b.sync();
        a.at(6_000).sync();
        assert_eq!(a.bodies(), ["Note from B"]);
    }

    #[test]
    fn an_upload_whose_answer_was_lost_is_not_a_conflict_with_later_edits() {
        let (server, a, _) = pair_with_one_note();
        a.at(5_000).edit(a.only(), "First edit");
        *server.after_storing.borrow_mut() = Some(Box::new(|| Err(HttpError::Network("connection lost".into()))));
        assert!(a.try_sync(MAX_BATCH_BYTES).is_err());
        a.at(6_000).edit(a.only(), "Second edit");
        a.sync();
        assert_eq!((a.bodies(), server.bodies_stored()), (vec!["Second edit".into()], vec!["Second edit".into()]));
    }

    #[test]
    fn a_note_locked_after_its_upload_went_unanswered_leaves_the_server() {
        let (server, a, _) = pair();
        let id = a.add("Diary");
        *server.after_storing.borrow_mut() = Some(Box::new(|| Err(HttpError::Network("connection lost".into()))));
        assert!(a.try_sync(MAX_BATCH_BYTES).is_err());
        a.at(3_000).with(|s| s.lock_note(id));
        let before = server.bodies.borrow().len();
        a.sync();
        assert!(server.bodies_stored().is_empty() && a.bodies().is_empty());
        assert_eq!((server.kinds_deleted(), a.with(|s| s.locked_notes()).len()), (vec![NOTE.to_owned()], 1));
        assert!(server.bodies.borrow()[before..].iter().all(|b| !b.contains("sealed1") && !b.contains("Diary")));
    }

    #[test]
    fn typing_while_a_sync_runs_keeps_one_note() {
        let (server, a, _) = pair_with_one_note();
        a.at(5_000).edit(a.only(), "First edit");
        let here = a.clone();
        *server.after_storing.borrow_mut() = Some(Box::new(move || {
            here.at(5_500).edit(here.only(), "Second edit");
            Ok(())
        }));
        a.sync();
        assert_eq!((a.bodies(), a.has_changes()), (vec!["Second edit".to_owned()], true));
        a.sync();
        assert_eq!(server.bodies_stored(), ["Second edit"]);
    }

    #[test]
    fn a_device_whose_clock_is_ahead_does_not_make_copies_on_the_other() {
        let (_, a, b) = pair_with_one_note();
        b.at(9_000).edit(b.only(), "First edit");
        b.sync();
        a.at(3_000).sync();
        b.at(9_500).edit(b.only(), "Second edit");
        b.sync();
        a.at(3_500).sync();
        assert_eq!(a.bodies(), ["Second edit"]);
    }

    #[test]
    fn an_edit_that_reaches_the_server_just_before_this_ones_is_still_kept() {
        let (server, a, b) = pair_with_one_note();
        a.at(5_000).edit(a.only(), "Note from A");
        b.at(6_000).edit(b.only(), "Note from B");
        let there = b.clone();
        *server.before_storing.borrow_mut() = Some(Box::new(move || there.sync()));
        a.sync();
        // The kept copy goes up with A's next sync, and B gets it on the one after.
        a.sync();
        b.sync();
        assert_eq!((a.bodies(), b.bodies()), (vec!["Note from A".to_owned(), "Note from B".to_owned()], vec!["Note from A".to_owned(), "Note from B".to_owned()]));
    }

    #[test]
    fn text_that_arrives_while_a_note_is_open_is_kept_beside_what_was_typed() {
        let (_, a, b) = pair();
        let id = a.add("Note");
        a.sync();
        b.sync();
        let seen = b.with(|s| s.note(b_only(s))).unwrap();
        a.at(5_000).edit(id, "Note from A");
        a.sync();
        b.at(6_000).sync();
        b.with(|s| s.save_note(seen.id, "Note typed in B", None, Some(seen.updated_at)));
        assert_eq!(b.bodies(), ["Note from A", "Note typed in B"]);
        let latest = b.with(|s| s.note(seen.id)).unwrap();
        b.with(|s| s.save_note(seen.id, "Note typed in B, more", None, Some(latest.updated_at)));
        assert_eq!(b.bodies(), ["Note from A", "Note typed in B, more"]);
    }

    fn b_only(s: &Store) -> i64 {
        s.snapshot().unwrap().notes[0].id
    }

    #[test]
    fn the_latest_change_wins() {
        let (_, a, b) = pair();
        let work = a.with(|s| s.create_folder("Work"));
        let id = a.add_in("Note", work);
        a.sync();
        b.sync();
        let here = b.at(3_000).with(|s| s.snapshot()).folders[1].id;
        b.with(|s| s.rename_folder(here, "Office"));
        b.with(|s| s.set_color(b_only(s), 2));
        b.sync();
        a.at(4_000).sync();
        assert_eq!(a.folders(), ["Notes", "Office"]);
        assert_eq!(a.with(|s| s.note(id)).unwrap().color, 2);
    }

    #[test]
    fn folders_with_the_same_name_become_one() {
        let (server, a, b) = pair();
        a.with(|s| s.create_folder("Work"));
        a.sync();
        let local = b.with(|s| s.create_folder("work"));
        b.add_in("In B's Work", local);
        b.sync();
        assert_eq!(b.folders().len(), 2);
        let folders = server.folders.borrow();
        let work: Vec<_> = folders.values().filter(|(_, f)| f.name.eq_ignore_ascii_case("work")).collect();
        assert_eq!(work.len(), 1);
        assert_eq!(server.notes.borrow().values().next().unwrap().1.folder_uid, work[0].1.uid);
    }

    #[test]
    fn pulling_follows_more_and_stores_the_cursor() {
        let (server, a, b) = pair();
        server.page.set(2);
        for i in 0..5 {
            a.add(&format!("Note {i}"));
        }
        a.sync();
        let before = server.requests.borrow().len();
        b.sync();
        let sinces: Vec<_> = server.requests.borrow()[before..].iter().map(|r| r.since).collect();
        assert_eq!(b.bodies().len(), 5);
        assert!(sinces.len() >= 3 && sinces[0] == 0 && sinces.is_sorted());

        let again = server.requests.borrow().len();
        b.at(3_000).sync();
        assert_eq!(server.requests.borrow()[again].since, server.seq.get());
        assert_eq!(server.requests.borrow().len(), again + 1);
    }

    #[test]
    fn a_failed_sync_leaves_the_cursor_for_next_time() {
        let (server, a, b) = pair();
        a.add("One");
        a.sync();
        *server.fail_next.borrow_mut() = Some(HttpError::Network("offline".into()));
        assert!(b.try_sync(MAX_BATCH_BYTES).is_err());
        assert_eq!(b.with(|s| meta(&s.db)), Some(Meta { user_id: Some("u1".into()), ..Default::default() }));
        b.sync();
        assert_eq!(b.bodies(), ["One"]);
    }

    #[test]
    fn pushes_go_in_batches_under_the_limit() {
        let (server, a, _) = pair();
        for i in 0..10 {
            a.add(&format!("Note {i} {}", "x".repeat(300)));
        }
        a.try_sync(2_000).unwrap();
        assert!(server.requests.borrow().iter().filter(|r| r.count() > 0).count() >= 3);
        assert!(server.bodies.borrow().iter().all(|b| b.len() <= 2_000));
        assert_eq!(server.notes.borrow().len(), 10);
        assert!(!a.has_changes());
    }

    fn sync_note(uid: &str, body: String) -> SyncNote {
        SyncNote {
            uid: uid.into(), folder_uid: "default".into(), body, doc: None, pinned: false, color: 0, created_at: 1, updated_at: 1, changed_at: 1, deleted_at: None, label_uids: vec![],
            priority: None, budget: None,
        }
    }

    #[test]
    fn batches_keep_under_the_limits_and_leave_out_what_can_never_fit() {
        let settings = Some(SyncSettings { values: Map::from_iter([("theme".to_owned(), json!("DARK"))]), changed_at: 5 });
        let notes: Vec<_> = (0..10).map(|i| sync_note(&format!("n{i}"), "x".repeat(300))).collect();
        let split = batches(SyncRequest { notes: notes.clone(), settings: settings.clone(), ..Default::default() }, 1_500);
        assert!(split.len() > 1 && split.iter().all(|r| json_size(r) <= 1_500));
        assert_eq!(split.iter().flat_map(|r| r.notes.clone()).collect::<Vec<_>>(), notes);
        assert!(split[0].settings == settings && split[1..].iter().all(|r| r.settings.is_none()));

        let deleted = (0..2_500).map(|i| SyncDeleted { kind: NOTE.into(), uid: format!("d{i}"), deleted_at: 1 }).collect();
        let sizes: Vec<_> = batches(SyncRequest { deleted, ..Default::default() }, MAX_BATCH_BYTES).iter().map(SyncRequest::count).collect();
        assert_eq!(sizes, [1000, 1000, 500]);

        let small = sync_note("small", "hi".into());
        let both = SyncRequest { notes: vec![sync_note("huge", "x".repeat(4_000_000)), small.clone()], ..Default::default() };
        assert_eq!(batches(both, MAX_BATCH_BYTES).into_iter().flat_map(|r| r.notes).collect::<Vec<_>>(), [small]);
        assert!(batches(SyncRequest::default(), MAX_BATCH_BYTES).is_empty());
    }

    #[test]
    fn nul_characters_are_left_out() {
        let (server, a, _) = pair();
        a.add("Bad\0text");
        a.sync();
        assert_eq!(server.bodies_stored(), ["Badtext"]);
    }

    #[test]
    fn settings_follow_the_account() {
        let (server, a, b) = pair();
        a.at(3_000).with(|s| s.set_setting("theme", &json!("DARK")));
        a.sync();
        let sent = server.settings.borrow().clone().unwrap().1.values;
        assert_eq!((&sent["theme"], &sent["groupByDate"], sent.len()), (&json!("DARK"), &json!(true), 7));

        b.at(1_000).with(|s| s.set_setting("groupByDate", &json!(false)));
        b.at(4_000).sync();
        assert_eq!((b.setting("theme"), b.setting("groupByDate"), b.setting(SYNCED_CHANGED_AT)), (json!("DARK"), json!(true), json!(3_000)));
        assert!(!b.has_changes());

        b.at(5_000).with(|s| s.set_setting("theme", &json!("LIGHT")));
        assert!(b.has_changes());
        b.sync();
        a.at(6_000).sync();
        assert_eq!(a.setting("theme"), json!("LIGHT"));
    }

    #[test]
    fn settings_from_a_newer_app_are_sent_back_and_bad_ones_ignored() {
        let (server, a, _) = pair();
        let values = Map::from_iter([("theme".to_owned(), json!("NEON")), ("sort".to_owned(), json!("TITLE")), ("fancy".to_owned(), json!(true)), ("odd".to_owned(), json!([1]))]);
        *server.settings.borrow_mut() = Some((server.next(), SyncSettings { values, changed_at: 500 }));
        a.sync();
        assert_eq!(a.setting("sort"), json!("TITLE"));
        a.with(|s| s.set_setting("theme", &json!("DARK")));
        a.sync();
        let sent = server.settings.borrow().clone().unwrap().1.values;
        assert_eq!((&sent["fancy"], &sent["theme"], sent.contains_key("odd")), (&json!(true), &json!("DARK"), false));
    }

    #[test]
    fn a_deleted_label_comes_off_notes() {
        let (server, a, _) = pair();
        let id = a.add("Tagged");
        let tag = a.with(|s| s.create_label("Tag")).unwrap();
        a.with(|s| s.set_label(id, tag, true));
        a.sync();
        let uid = server.labels.borrow().keys().next().unwrap().clone();
        server.delete(SyncDeleted { kind: LABEL.into(), uid, deleted_at: 2_000 });
        a.at(3_000).sync();
        let now = a.with(|s| s.snapshot());
        assert!(now.labels.is_empty() && now.notes[0].labels.is_empty() && now.notes[0].body == "Tagged");
    }

    #[test]
    fn a_note_changed_here_after_it_was_deleted_elsewhere_is_kept() {
        let (server, a, _) = pair();
        let id = a.add("Note");
        a.sync();
        a.at(5_000).edit(id, "Note, edited");
        let uid = server.notes.borrow().keys().next().unwrap().clone();
        server.delete(SyncDeleted { kind: NOTE.into(), uid, deleted_at: 2_000 });
        a.sync();
        assert_eq!((a.bodies(), server.bodies_stored()), (vec!["Note, edited".into()], vec!["Note, edited".into()]));
    }

    #[test]
    fn a_trashed_note_never_here_is_left_alone() {
        let (server, a, b) = pair();
        let id = a.add("Gone");
        a.with(|s| s.delete_note(id));
        a.sync();
        b.sync();
        b.at(3_000).sync();
        assert!(b.with(|s| s.snapshot()).notes.is_empty());
        assert_eq!(server.bodies_stored(), ["Gone"]);
        assert!(server.kinds_deleted().is_empty());
    }

    #[test]
    fn info_says_when_changes_are_waiting() {
        let (_, a, _) = pair();
        assert_eq!(a.with(|s| s.sync_info()).last_sync_at, None);
        a.add("New");
        a.sync();
        assert_eq!(a.with(|s| s.sync_info()), SyncInfo { last_sync_at: Some(1_000), has_changes: false });
        a.at(2_000).with(|s| s.create_folder("Later"));
        assert!(a.has_changes());
        a.with(|s| s.claim("someone else"));
        assert_eq!(a.with(|s| s.sync_info()).last_sync_at, None);
    }

    #[test]
    fn what_was_deleted_while_signed_out_goes_up_for_the_same_account() {
        let (server, a, b) = pair();
        let old = a.add("Old");
        a.add("Keep");
        a.sync();
        b.sync();
        a.at(3_000).erase(old);
        a.at(4_000).sync();
        assert_eq!((server.bodies_stored(), server.kinds_deleted()), (vec!["Keep".to_owned()], vec![NOTE.to_owned()]));
        b.at(5_000).sync();
        assert_eq!(b.bodies(), ["Keep"]);
    }

    #[test]
    fn another_account_starts_fresh() {
        let (_, mut a, _) = pair();
        let old = a.add("Old");
        a.add("Keep");
        a.sync();
        a.at(2_000).erase(old);
        let second = Rc::new(FakeServer::default());
        a.server = second.clone();
        a.user = "u2".into();
        a.sync();
        assert_eq!(second.requests.borrow()[0].since, 0);
        assert!(second.kinds_deleted().is_empty());
        assert_eq!(second.bodies_stored(), ["Keep"]);
    }

    #[test]
    fn priority_notes_are_saved_even_when_the_others_do_not_fit() {
        let (server, a, _) = pair();
        let old = a.add("Old");
        a.sync();
        a.at(2_000).add("Plain");
        let wanted = a.add("Wanted");
        a.with(|s| s.set_priority(wanted, true));
        a.erase(old);
        server.refuse_plain_notes.set(true);
        assert!(a.try_sync(MAX_BATCH_BYTES).is_err());
        assert_eq!((server.bodies_stored(), server.kinds_deleted().len()), (vec!["Wanted".to_owned()], 1));
        assert!(a.has_changes());

        server.refuse_plain_notes.set(false);
        let before = server.requests.borrow().len();
        a.sync();
        let sent: Vec<_> = server.requests.borrow()[before..].iter().flat_map(|r| r.notes.clone()).map(|n| n.body).collect();
        assert_eq!(sent, ["Plain"]);
        assert!(!a.has_changes());
    }

    #[test]
    fn the_priority_list_is_the_same_everywhere() {
        let (_, a, b) = pair();
        let id = a.add("Wanted");
        a.with(|s| s.set_priority(id, true));
        a.sync();
        b.sync();
        assert!(b.with(|s| s.note(b_only(s))).unwrap().priority);
        b.at(3_000).with(|s| s.set_priority(b_only(s), false));
        b.sync();
        a.at(4_000).sync();
        assert!(!a.with(|s| s.note(id)).unwrap().priority);
    }

    #[test]
    fn a_budget_is_the_same_everywhere_and_can_be_removed() {
        let (server, a, b) = pair();
        let id = a.add("Trip");
        a.with(|s| s.set_budget(id, 30_000_000));
        a.sync();
        assert!(server.bodies.borrow().iter().any(|body| body.contains(r#""budget":30000000"#)));
        b.sync();
        assert_eq!(b.with(|s| s.note(b_only(s))).unwrap().budget, 30_000_000);
        b.at(3_000).with(|s| s.set_budget(b_only(s), 0));
        b.sync();
        a.at(4_000).sync();
        assert_eq!(a.with(|s| s.note(id)).unwrap().budget, 0);
    }

    #[test]
    fn a_server_that_does_not_know_budgets_never_takes_one_away() {
        let (server, a, _) = pair();
        let id = a.add("Trip");
        a.with(|s| s.set_budget(id, 500));
        a.sync();
        let forget = |body: &str, at: i64| {
            let seq = server.next();
            for (had, note) in server.notes.borrow_mut().values_mut() {
                *had = seq;
                *note = SyncNote { body: body.into(), budget: None, changed_at: at, updated_at: at, ..note.clone() };
            }
        };
        forget("Trip to Bagan", 5_000);
        a.at(6_000).sync();
        let note = a.with(|s| s.note(id)).unwrap();
        assert_eq!((note.body.as_str(), note.budget), ("Trip to Bagan", 500));
    }

    #[test]
    fn a_budget_the_version_before_left_out_is_picked_up() {
        let (_, a, b) = pair();
        let id = a.add("Trip");
        a.with(|s| s.set_budget(id, 500));
        a.sync();
        b.sync();
        let forget = |s: &mut Store| {
            s.db.execute_batch("UPDATE notes SET budget = 0; UPDATE sync_meta SET cursor = 0;")?;
            Ok(())
        };
        b.with(forget);
        b.at(3_000).sync();
        assert_eq!(b.with(|s| s.note(b_only(s))).unwrap().budget, 500);
        assert!(!b.has_changes());
    }

    #[test]
    fn a_locked_note_never_sends_its_budget() {
        let (server, a, _) = pair();
        let id = a.add("Secret");
        a.with(|s| s.set_budget(id, 777));
        a.with(|s| s.lock_note(id));
        a.sync();
        assert!(server.bodies.borrow().iter().all(|body| !body.contains("777")));
    }

    #[test]
    fn a_sparse_response_reads_back() {
        let r: SyncResponse = serde_json::from_str(r#"{"cursor":3,"more":false,"settings":null,"notes":[{"uid":"n","folderUid":null,"body":"x","createdAt":1,"updatedAt":1,"changedAt":1}]}"#).unwrap();
        assert_eq!(r.notes[0], sync_note("n", "x".into()));
    }
}
