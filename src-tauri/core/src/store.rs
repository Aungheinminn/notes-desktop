use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::richdoc::reads_the_same;
use crate::vault::{is_sealed, Keys, Protect};

pub(crate) const DEFAULT_FOLDER_ID: i64 = 1;
const DELETED_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Settings that follow the account through server sync; the rest stay on this PC.
pub(crate) const SYNCED_SETTINGS: [&str; 7] = ["theme", "language", "sort", "groupByDate", "ruledLines", "noteColors", "textSize"];
pub(crate) const SYNCED_CHANGED_AT: &str = "syncedChangedAt";

/// `uid` names a row across devices, since `id` is only unique on one. `updatedAt` moves for text alone because
/// lists sort by it; `changedAt` moves for every change, which is what merging needs.
const SCHEMA_1: &str = "
CREATE TABLE folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    uid TEXT NOT NULL UNIQUE,
    changedAt INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE notes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    folderId INTEGER NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    body TEXT NOT NULL,
    doc TEXT,
    createdAt INTEGER NOT NULL,
    updatedAt INTEGER NOT NULL,
    changedAt INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    deletedAt INTEGER,
    color INTEGER NOT NULL DEFAULT 0,
    locked INTEGER NOT NULL DEFAULT 0,
    priority INTEGER NOT NULL DEFAULT 0,
    uid TEXT NOT NULL UNIQUE
);
CREATE INDEX notes_folder ON notes(folderId);
CREATE TABLE labels (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    uid TEXT NOT NULL UNIQUE,
    changedAt INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE note_labels (
    noteId INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    labelId INTEGER NOT NULL REFERENCES labels(id) ON DELETE CASCADE,
    PRIMARY KEY (noteId, labelId)
);
CREATE INDEX note_labels_label ON note_labels(labelId);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
INSERT INTO folders (id, name, uid) VALUES (1, 'Notes', 'default');
";

/// The keys of locked notes, each already encrypted; see `vault.rs`.
const SCHEMA_2: &str = "CREATE TABLE vault (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

/// `synced` holds each item as the server last had it: a row here whose `changedAt` differs has changes to send, and
/// an entry with nothing left here, or only a locked note, was deleted for good or locked since. `sync_meta` survives
/// signing out so the same account carries on after. `account` is encrypted for this Windows account.
const SCHEMA_3: &str = "
CREATE TABLE synced (
    kind TEXT NOT NULL,
    uid TEXT NOT NULL,
    changedAt INTEGER NOT NULL,
    PRIMARY KEY (kind, uid)
);
CREATE TABLE sync_meta (
    id INTEGER PRIMARY KEY CHECK (id = 0),
    cursor INTEGER NOT NULL,
    lastSyncAt INTEGER NOT NULL,
    settingsAt INTEGER NOT NULL,
    userId TEXT
);
CREATE TABLE account (id INTEGER PRIMARY KEY CHECK (id = 0), sealed TEXT NOT NULL);
";

/// What Google Drive had last, for this account; see `drive.rs`.
const SCHEMA_4: &str = "CREATE TABLE drive (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

/// Budgets. A version from before them took notes without theirs, so everything is asked for once more.
const SCHEMA_5: &str = "
ALTER TABLE notes ADD COLUMN budget INTEGER NOT NULL DEFAULT 0;
UPDATE sync_meta SET cursor = 0;
";

/// Each brings the database one version on. Only ever add to the end.
const MIGRATIONS: [&str; 5] = [SCHEMA_1, SCHEMA_2, SCHEMA_3, SCHEMA_4, SCHEMA_5];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("these notes were saved by a newer version of Notenest")]
    NewerSchema,
    #[error("encryption: {0}")]
    Crypto(&'static str),
    #[error("locked notes are closed")]
    VaultClosed,
    /// Not a backup this version can read.
    #[error("backup: {0}")]
    Backup(String),
    /// The key file in Google Drive was changed or damaged.
    #[error("key file: {0}")]
    KeyFile(&'static str),
    #[error("file: {0}")]
    File(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Folder {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Label {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: i64,
    pub folder_id: i64,
    pub body: String,
    /// In lists this is only filled for notes with colored text, which is all a card needs it for.
    pub doc: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub pinned: bool,
    pub deleted_at: Option<i64>,
    pub color: i64,
    pub priority: bool,
    /// In hundredths of a kyat; 0 is no budget.
    pub budget: i64,
    /// Hidden from every list, count and search; only the Locked notes list shows it.
    pub locked: bool,
    pub labels: Vec<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewNote {
    pub folder_id: i64,
    pub body: String,
    pub doc: Option<String>,
    pub pinned: bool,
    pub color: i64,
    pub priority: bool,
    pub budget: i64,
    pub locked: bool,
    pub labels: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub folders: Vec<Folder>,
    pub labels: Vec<Label>,
    pub notes: Vec<Note>,
    pub settings: Map<String, Value>,
}

pub struct Store {
    pub(crate) db: Connection,
    clock: Box<dyn Fn() -> i64 + Send>,
    pub(crate) protect: Box<dyn Protect>,
    /// Only while locked notes are open.
    pub(crate) keys: Option<Keys>,
}

pub(crate) fn new_uid() -> String {
    Uuid::new_v4().simple().to_string()
}

pub(crate) fn system_clock() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn note_from(row: &Row) -> rusqlite::Result<Note> {
    let labels: Option<String> = row.get("labelIds")?;
    Ok(Note {
        id: row.get("id")?,
        folder_id: row.get("folderId")?,
        body: row.get("body")?,
        doc: row.get("doc")?,
        created_at: row.get("createdAt")?,
        updated_at: row.get("updatedAt")?,
        pinned: row.get("pinned")?,
        deleted_at: row.get("deletedAt")?,
        color: row.get("color")?,
        priority: row.get("priority")?,
        budget: row.get("budget")?,
        locked: row.get("locked")?,
        labels: labels.map(|ids| ids.split(',').filter_map(|id| id.parse().ok()).collect()).unwrap_or_default(),
    })
}

const NOTE_COLUMNS: &str = "n.id, n.folderId, n.body, n.createdAt, n.updatedAt, n.pinned, n.deletedAt, n.color, n.priority, n.budget, n.locked,
    (SELECT group_concat(labelId) FROM note_labels WHERE noteId = n.id) AS labelIds";
const LIST_DOC: &str = "CASE WHEN instr(n.doc, '\"colors\"') > 0 THEN n.doc END AS doc";

impl Store {
    pub fn open(path: &Path, protect: Box<dyn Protect>) -> Result<Store> {
        Self::with(Connection::open(path)?, protect, Box::new(system_clock))
    }

    pub(crate) fn with(mut db: Connection, protect: Box<dyn Protect>, clock: Box<dyn Fn() -> i64 + Send>) -> Result<Store> {
        db.pragma_update(None, "foreign_keys", true)?;
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let done = usize::try_from(version).unwrap_or(0);
        if done > MIGRATIONS.len() {
            return Err(Error::NewerSchema);
        }
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(done) {
            let tx = db.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i as i64 + 1)?;
            tx.commit()?;
        }
        Ok(Store { db, clock, protect, keys: None })
    }

    pub(crate) fn now(&self) -> i64 {
        (self.clock)()
    }

    /// Everything but locked notes. Ones in Recently Deleted are listed there without their text.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let folders = self
            .db
            .prepare("SELECT id, name FROM folders ORDER BY id != 1, name COLLATE NOCASE, id")?
            .query_map([], |r| Ok(Folder { id: r.get(0)?, name: r.get(1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let labels = self
            .db
            .prepare("SELECT id, name FROM labels ORDER BY name COLLATE NOCASE, id")?
            .query_map([], |r| Ok(Label { id: r.get(0)?, name: r.get(1)? }))?
            .collect::<rusqlite::Result<_>>()?;
        let mut notes: Vec<Note> = self
            .db
            .prepare(&format!("SELECT {NOTE_COLUMNS}, {LIST_DOC} FROM notes n WHERE n.locked = 0 OR n.deletedAt IS NOT NULL"))?
            .query_map([], note_from)?
            .collect::<rusqlite::Result<_>>()?;
        notes.iter_mut().filter(|n| n.locked).for_each(conceal);
        Ok(Snapshot { folders, labels, notes, settings: self.settings()? })
    }

    pub fn settings(&self) -> Result<Map<String, Value>> {
        let mut stmt = self.db.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Map::new();
        for row in rows {
            let (key, value) = row?;
            out.insert(key, serde_json::from_str(&value)?);
        }
        Ok(out)
    }

    pub fn set_setting(&mut self, key: &str, value: &Value) -> Result<()> {
        let now = self.now();
        let last = self.settings()?.get(SYNCED_CHANGED_AT).and_then(Value::as_i64).unwrap_or(0);
        let put = "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = ?2";
        let tx = self.db.transaction()?;
        tx.execute(put, params![key, value.to_string()])?;
        if SYNCED_SETTINGS.contains(&key) {
            // Never older than what was last taken from the server, even if this PC's clock is behind.
            tx.execute(put, params![SYNCED_CHANGED_AT, now.max(last + 1).to_string()])?;
        }
        Ok(tx.commit()?)
    }

    /// The Locked notes list, with its text readable.
    pub fn locked_notes(&self) -> Result<Vec<Note>> {
        if self.keys.is_none() && self.vault_exists()? {
            return Err(Error::VaultClosed);
        }
        let mut notes: Vec<Note> = self
            .db
            .prepare(&format!("SELECT {NOTE_COLUMNS}, n.doc FROM notes n WHERE n.locked = 1 AND n.deletedAt IS NULL"))?
            .query_map([], note_from)?
            .collect::<rusqlite::Result<_>>()?;
        // A note no key here opens stays out of the list, as on Android.
        notes.retain_mut(|n| self.reveal(n).is_ok());
        for note in &mut notes {
            note.doc = note.doc.take().filter(|doc| doc.contains("\"colors\""));
        }
        Ok(notes)
    }

    fn reveal(&self, note: &mut Note) -> Result<()> {
        if is_sealed(&note.body) {
            (note.body, note.doc) = self.unseal(&note.body, note.doc.as_deref())?;
        }
        Ok(())
    }

    fn raw(&self, id: i64) -> Result<Option<Note>> {
        let sql = format!("SELECT {NOTE_COLUMNS}, n.doc FROM notes n WHERE n.id = ?1");
        Ok(self.db.query_row(&sql, [id], note_from).optional()?)
    }

    /// One note with its full doc. A locked one in Recently Deleted comes without its text.
    pub fn note(&self, id: i64) -> Result<Option<Note>> {
        let Some(mut note) = self.raw(id)? else { return Ok(None) };
        if note.locked && note.deleted_at.is_some() {
            conceal(&mut note);
        } else {
            self.reveal(&mut note)?;
        }
        Ok(Some(note))
    }

    fn listed(&self, id: i64) -> Result<Option<Note>> {
        let mut note = self.note(id)?;
        if let Some(note) = &mut note {
            note.doc = note.doc.take().filter(|doc| doc.contains("\"colors\""));
        }
        Ok(note)
    }

    pub fn create_note(&mut self, new: &NewNote) -> Result<Option<Note>> {
        let now = self.now();
        let (body, doc) = if new.locked { self.seal(&new.body, new.doc.as_deref())? } else { (new.body.clone(), new.doc.clone()) };
        let tx = self.db.transaction()?;
        // The folder may have been deleted while the note was still an unsaved draft.
        tx.execute(
            "INSERT INTO notes (folderId, body, doc, createdAt, updatedAt, changedAt, pinned, color, priority, budget, locked, uid)
             VALUES (coalesce((SELECT id FROM folders WHERE id = ?1), ?2), ?3, ?4, ?5, ?5, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![new.folder_id, DEFAULT_FOLDER_ID, body, doc, now, new.pinned, new.color, new.priority, new.budget.max(0), new.locked, new_uid()],
        )?;
        let id = tx.last_insert_rowid();
        for label in &new.labels {
            attach(&tx, id, *label)?;
        }
        tx.commit()?;
        self.listed(id)
    }

    /// Leaves the dates alone when nothing changed, so opening a note doesn't move it to the top. `seen` is the
    /// `updated_at` of the text the editor started from: when sync has brought in another since, that text is kept as
    /// a note of its own rather than written over.
    pub fn save_note(&mut self, id: i64, body: &str, doc: Option<&str>, seen: Option<i64>) -> Result<Option<Note>> {
        let Some(current) = self.note(id)? else { return Ok(None) };
        if current.locked && current.deleted_at.is_some() {
            return self.listed(id);
        }
        if (current.body.as_str(), current.doc.as_deref()) != (body, doc) {
            let shown = (current.body.as_str(), current.doc.as_deref());
            if seen.is_some_and(|at| at != current.updated_at) && !reads_the_same(shown, (body, doc)) {
                crate::merge::keep_copy(&self.db, id)?;
            }
            let (body, doc) = if current.locked { self.seal(body, doc)? } else { (body.to_owned(), doc.map(str::to_owned)) };
            let now = self.now();
            self.db.execute("UPDATE notes SET body = ?2, doc = ?3, updatedAt = ?4, changedAt = ?4 WHERE id = ?1", params![id, body, doc, now])?;
        }
        self.listed(id)
    }

    /// For notes left empty, which skip Recently Deleted.
    pub fn discard_note(&mut self, id: i64) -> Result<()> {
        // A locked note reads as empty while the vault is closed; that must never count as left empty.
        if self.raw(id)?.is_some_and(|n| n.locked) && self.keys.is_none() {
            return Err(Error::VaultClosed);
        }
        self.db.execute("DELETE FROM notes WHERE id = ?1 AND deletedAt IS NULL", [id])?;
        Ok(())
    }

    fn write_locked(&mut self, id: i64, (body, doc): (String, Option<String>), locked: bool) -> Result<()> {
        let now = self.now();
        self.db.execute("UPDATE notes SET body = ?2, doc = ?3, locked = ?4, changedAt = ?5 WHERE id = ?1", params![id, body, doc, locked, now])?;
        Ok(())
    }

    /// Seals and hides a note. Needs no PIN, since sealing only takes the public key. Returns it as it was, for
    /// `undo_lock`.
    pub fn lock_note(&mut self, id: i64) -> Result<Option<Note>> {
        let Some(before) = self.raw(id)?.filter(|n| !n.locked) else { return Ok(None) };
        let sealed = self.seal(&before.body, before.doc.as_deref())?;
        self.write_locked(id, sealed, true)?;
        Ok(Some(before))
    }

    pub fn undo_lock(&mut self, id: i64, body: String, doc: Option<String>) -> Result<()> {
        self.write_locked(id, (body, doc), false)
    }

    /// Only works while locked notes are open.
    pub fn unlock_note(&mut self, id: i64) -> Result<()> {
        let Some(note) = self.raw(id)?.filter(|n| n.locked) else { return Ok(()) };
        let plain = self.unseal(&note.body, note.doc.as_deref())?;
        self.write_locked(id, plain, false)
    }

    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> Result<()> {
        self.db.execute("UPDATE notes SET pinned = ?2, changedAt = ?3 WHERE id = ?1", params![id, pinned, self.now()])?;
        Ok(())
    }

    pub fn set_priority(&mut self, id: i64, priority: bool) -> Result<()> {
        self.db.execute("UPDATE notes SET priority = ?2, changedAt = ?3 WHERE id = ?1", params![id, priority, self.now()])?;
        Ok(())
    }

    pub fn set_budget(&mut self, id: i64, budget: i64) -> Result<()> {
        self.db.execute("UPDATE notes SET budget = ?2, changedAt = ?3 WHERE id = ?1", params![id, budget.max(0), self.now()])?;
        Ok(())
    }

    /// The note's uid, and the name its payments show in Kashy: none while it is locked.
    pub fn kashy_name(&self, id: i64) -> Result<Option<(String, String)>> {
        let read = |r: &Row| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?));
        let found = self.db.query_row("SELECT uid, body, locked FROM notes WHERE id = ?1", [id], read).optional()?;
        Ok(found.map(|(uid, body, locked)| (uid, if locked { String::new() } else { crate::kashy::title_of(&body) })))
    }

    /// The locked notes, which must have no name in Kashy.
    pub fn locked_uids(&self) -> Result<Vec<String>> {
        Ok(self.db.prepare("SELECT uid FROM notes WHERE locked = 1")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_color(&mut self, id: i64, color: i64) -> Result<()> {
        self.db.execute("UPDATE notes SET color = ?2, changedAt = ?3 WHERE id = ?1", params![id, color, self.now()])?;
        Ok(())
    }

    pub fn move_note(&mut self, id: i64, folder_id: i64) -> Result<()> {
        self.db.execute("UPDATE notes SET folderId = ?2, changedAt = ?3 WHERE id = ?1", params![id, folder_id, self.now()])?;
        Ok(())
    }

    pub fn set_label(&mut self, id: i64, label_id: i64, on: bool) -> Result<()> {
        let now = self.now();
        let tx = self.db.transaction()?;
        if on {
            attach(&tx, id, label_id)?;
        } else {
            tx.execute("DELETE FROM note_labels WHERE noteId = ?1 AND labelId = ?2", params![id, label_id])?;
        }
        tx.execute("UPDATE notes SET changedAt = ?2 WHERE id = ?1", params![id, now])?;
        Ok(tx.commit()?)
    }

    pub fn delete_note(&mut self, id: i64) -> Result<()> {
        self.db.execute("UPDATE notes SET deletedAt = ?2, changedAt = ?2 WHERE id = ?1", params![id, self.now()])?;
        Ok(())
    }

    pub fn restore_note(&mut self, id: i64) -> Result<()> {
        self.db.execute("UPDATE notes SET deletedAt = NULL, changedAt = ?2 WHERE id = ?1", params![id, self.now()])?;
        Ok(())
    }

    /// Only touches notes already in Recently Deleted, so a stale id can never remove a live note.
    pub fn delete_forever(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM notes WHERE id = ?1 AND deletedAt IS NOT NULL", [id])?;
        Ok(())
    }

    pub fn empty_deleted(&mut self) -> Result<()> {
        self.db.execute("DELETE FROM notes WHERE deletedAt IS NOT NULL", [])?;
        Ok(())
    }

    pub fn purge_expired(&mut self) -> Result<()> {
        self.db.execute("DELETE FROM notes WHERE deletedAt < ?1", [self.now() - DELETED_RETENTION_MS])?;
        Ok(())
    }

    pub fn create_folder(&mut self, name: &str) -> Result<i64> {
        self.db.execute("INSERT INTO folders (name, uid, changedAt) VALUES (?1, ?2, ?3)", params![name.trim(), new_uid(), self.now()])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn rename_folder(&mut self, id: i64, name: &str) -> Result<()> {
        self.db.execute("UPDATE folders SET name = ?2, changedAt = ?3 WHERE id = ?1", params![id, name.trim(), self.now()])?;
        Ok(())
    }

    /// Moves the folder's notes to Recently Deleted instead of cascading them away, and parks them in the default
    /// folder so restoring one has somewhere to go.
    pub fn delete_folder(&mut self, id: i64) -> Result<()> {
        if id == DEFAULT_FOLDER_ID {
            return Ok(());
        }
        let now = self.now();
        let tx = self.db.transaction()?;
        tx.execute("UPDATE notes SET deletedAt = ?2, changedAt = ?2 WHERE folderId = ?1 AND deletedAt IS NULL", params![id, now])?;
        tx.execute("UPDATE notes SET folderId = ?2 WHERE folderId = ?1", params![id, DEFAULT_FOLDER_ID])?;
        tx.execute("DELETE FROM folders WHERE id = ?1", [id])?;
        Ok(tx.commit()?)
    }

    fn label_name_taken(&self, name: &str, except: i64) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM labels WHERE name = ?1 COLLATE NOCASE AND id != ?2)";
        Ok(self.db.query_row(sql, params![name.trim(), except], |r| r.get(0))?)
    }

    /// None when the name is taken.
    pub fn create_label(&mut self, name: &str) -> Result<Option<i64>> {
        if self.label_name_taken(name, 0)? {
            return Ok(None);
        }
        self.db.execute("INSERT INTO labels (name, uid, changedAt) VALUES (?1, ?2, ?3)", params![name.trim(), new_uid(), self.now()])?;
        Ok(Some(self.db.last_insert_rowid()))
    }

    pub fn rename_label(&mut self, id: i64, name: &str) -> Result<()> {
        if !self.label_name_taken(name, id)? {
            self.db.execute("UPDATE labels SET name = ?2, changedAt = ?3 WHERE id = ?1", params![id, name.trim(), self.now()])?;
        }
        Ok(())
    }

    pub fn delete_label(&mut self, id: i64) -> Result<()> {
        let now = self.now();
        let tx = self.db.transaction()?;
        tx.execute("UPDATE notes SET changedAt = ?2 WHERE id IN (SELECT noteId FROM note_labels WHERE labelId = ?1)", params![id, now])?;
        tx.execute("DELETE FROM labels WHERE id = ?1", [id])?;
        Ok(tx.commit()?)
    }
}

/// Takes out what a list may not show of a locked note.
fn conceal(note: &mut Note) {
    note.body.clear();
    note.doc = None;
    note.budget = 0;
}

/// Does nothing if the label was deleted meanwhile, such as one picked for a note that wasn't saved yet.
fn attach(db: &Connection, note_id: i64, label_id: i64) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO note_labels (noteId, labelId) SELECT ?1, id FROM labels WHERE id = ?2",
        params![note_id, label_id],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::vault::tests::FakeProtect;
    use crate::vault::PinCheck;

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn store() -> (Store, Arc<AtomicI64>) {
        let now = Arc::new(AtomicI64::new(100 * DAY));
        let read = now.clone();
        (Store::with(Connection::open_in_memory().unwrap(), Box::new(FakeProtect), Box::new(move || read.load(Ordering::SeqCst))).unwrap(), now)
    }

    fn add(s: &mut Store, body: &str, folder_id: i64) -> i64 {
        s.create_note(&NewNote { folder_id, body: body.into(), ..Default::default() }).unwrap().unwrap().id
    }

    fn changed_at(s: &Store, id: i64) -> i64 {
        s.db.query_row("SELECT changedAt FROM notes WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_new_database_has_only_the_default_folder() {
        let (s, _) = store();
        let snap = s.snapshot().unwrap();
        assert_eq!(snap.folders, vec![Folder { id: 1, name: "Notes".into() }]);
        assert!(snap.notes.is_empty() && snap.labels.is_empty());
    }

    #[test]
    fn saving_the_same_text_keeps_the_dates() {
        let (mut s, now) = store();
        let id = add(&mut s, "Trip", 1);
        now.fetch_add(DAY, Ordering::SeqCst);
        let same = s.save_note(id, "Trip", None, None).unwrap().unwrap();
        assert_eq!(same.updated_at, 100 * DAY);
        let edited = s.save_note(id, "Trip\nPack", None, None).unwrap().unwrap();
        assert_eq!(edited.updated_at, 101 * DAY);
        assert_eq!(edited.created_at, 100 * DAY);
    }

    #[test]
    fn making_a_rich_note_plain_again_is_a_change() {
        let (mut s, now) = store();
        let id = add(&mut s, "Trip", 1);
        s.save_note(id, "Trip", Some("{}"), None).unwrap();
        now.fetch_add(DAY, Ordering::SeqCst);
        assert_eq!(s.save_note(id, "Trip", None, None).unwrap().unwrap().updated_at, 101 * DAY);
    }

    #[test]
    fn pinning_changes_changed_at_but_not_updated_at() {
        let (mut s, now) = store();
        let id = add(&mut s, "Trip", 1);
        now.fetch_add(DAY, Ordering::SeqCst);
        s.set_pinned(id, true).unwrap();
        let note = s.note(id).unwrap().unwrap();
        assert!(note.pinned);
        assert_eq!(note.updated_at, 100 * DAY);
        assert_eq!(changed_at(&s, id), 101 * DAY);
    }

    #[test]
    fn a_budget_changes_changed_at_but_not_updated_at() {
        let (mut s, now) = store();
        let id = add(&mut s, "Trip", 1);
        now.fetch_add(DAY, Ordering::SeqCst);
        s.set_budget(id, 30_000_000).unwrap();
        let note = s.note(id).unwrap().unwrap();
        assert_eq!((note.budget, note.updated_at, changed_at(&s, id)), (30_000_000, 100 * DAY, 101 * DAY));
        assert_eq!(s.snapshot().unwrap().notes[0].budget, 30_000_000);
        s.set_budget(id, 0).unwrap();
        assert_eq!(s.note(id).unwrap().unwrap().budget, 0);
        let new = NewNote { folder_id: 1, body: "Bagan".into(), budget: 500, ..Default::default() };
        assert_eq!(s.create_note(&new).unwrap().unwrap().budget, 500);
    }

    #[test]
    fn a_locked_note_keeps_its_budget_but_gives_kashy_no_name() {
        let (mut s, _) = with_pin();
        let id = add(&mut s, "\n☐ Bagan trip \nHotel", 1);
        s.set_budget(id, 500).unwrap();
        let (uid, name) = s.kashy_name(id).unwrap().unwrap();
        assert_eq!(name, "Bagan trip");
        s.lock_note(id).unwrap();
        assert_eq!(s.kashy_name(id).unwrap(), Some((uid.clone(), String::new())));
        assert_eq!(s.locked_uids().unwrap(), [uid]);
        s.unlock_note(id).unwrap();
        assert_eq!(s.note(id).unwrap().unwrap().budget, 500);
        assert_eq!(s.kashy_name(99).unwrap(), None);
    }

    #[test]
    fn a_database_from_before_budgets_keeps_its_notes_and_asks_for_everything_again() {
        let db = Connection::open_in_memory().unwrap();
        for sql in &MIGRATIONS[..4] {
            db.execute_batch(sql).unwrap();
        }
        db.pragma_update(None, "user_version", 4).unwrap();
        db.execute_batch(
            "INSERT INTO notes (folderId, body, createdAt, updatedAt, changedAt, uid) VALUES (1, 'Trip', 1, 2, 3, 'n1');
             INSERT INTO sync_meta VALUES (0, 42, 7, 5, 'u1');",
        ).unwrap();
        let s = Store::with(db, Box::new(FakeProtect), Box::new(system_clock)).unwrap();
        let note = s.snapshot().unwrap().notes.remove(0);
        assert_eq!((note.body.as_str(), note.budget, changed_at(&s, note.id)), ("Trip", 0, 3));
        let meta = s.db.query_row("SELECT cursor, lastSyncAt, userId FROM sync_meta", [], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))).unwrap();
        assert_eq!(meta, (0, 7, "u1".to_owned()));
    }

    #[test]
    fn deleting_a_folder_moves_its_notes_to_recently_deleted() {
        let (mut s, _) = store();
        let work = s.create_folder(" Work ").unwrap();
        let id = add(&mut s, "Plan", work);
        s.delete_folder(work).unwrap();
        let note = s.note(id).unwrap().unwrap();
        assert_eq!((note.folder_id, note.deleted_at), (1, Some(100 * DAY)));
        s.restore_note(id).unwrap();
        assert_eq!(s.note(id).unwrap().unwrap().deleted_at, None);
    }

    #[test]
    fn the_default_folder_cannot_be_deleted() {
        let (mut s, _) = store();
        s.delete_folder(1).unwrap();
        assert_eq!(s.snapshot().unwrap().folders.len(), 1);
    }

    #[test]
    fn expired_notes_are_purged_after_30_days() {
        let (mut s, now) = store();
        let id = add(&mut s, "Old", 1);
        s.delete_note(id).unwrap();
        now.fetch_add(30 * DAY, Ordering::SeqCst);
        s.purge_expired().unwrap();
        assert!(s.note(id).unwrap().is_some());
        now.fetch_add(1, Ordering::SeqCst);
        s.purge_expired().unwrap();
        assert!(s.note(id).unwrap().is_none());
    }

    #[test]
    fn delete_forever_and_discard_only_touch_their_own_side() {
        let (mut s, _) = store();
        let id = add(&mut s, "Live", 1);
        s.delete_forever(id).unwrap();
        assert!(s.note(id).unwrap().is_some());
        s.delete_note(id).unwrap();
        s.discard_note(id).unwrap();
        assert!(s.note(id).unwrap().is_some());
        s.delete_forever(id).unwrap();
        assert!(s.note(id).unwrap().is_none());
    }

    #[test]
    fn label_names_are_unique_ignoring_case() {
        let (mut s, _) = store();
        let home = s.create_label("Home").unwrap().unwrap();
        assert_eq!(s.create_label(" home ").unwrap(), None);
        let work = s.create_label("Work").unwrap().unwrap();
        s.rename_label(work, "HOME").unwrap();
        s.rename_label(home, "HOME").unwrap();
        let names: Vec<_> = s.snapshot().unwrap().labels.into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["HOME", "Work"]);
    }

    #[test]
    fn deleting_a_label_keeps_its_notes_and_marks_them_changed() {
        let (mut s, now) = store();
        let label = s.create_label("Home").unwrap().unwrap();
        let new = NewNote { folder_id: 1, body: "Rent".into(), labels: vec![label, 99], ..Default::default() };
        let id = s.create_note(&new).unwrap().unwrap().id;
        assert_eq!(s.note(id).unwrap().unwrap().labels, [label]);
        now.fetch_add(DAY, Ordering::SeqCst);
        s.delete_label(label).unwrap();
        assert!(s.note(id).unwrap().unwrap().labels.is_empty());
        assert_eq!(changed_at(&s, id), 101 * DAY);
    }

    #[test]
    fn a_draft_from_a_deleted_folder_lands_in_the_default_one() {
        let (mut s, _) = store();
        let id = add(&mut s, "Late", 42);
        assert_eq!(s.note(id).unwrap().unwrap().folder_id, 1);
    }

    #[test]
    fn lists_carry_the_doc_only_for_colored_text() {
        let (mut s, _) = store();
        let plain = add(&mut s, "Plain", 1);
        let colored = add(&mut s, "Colored", 1);
        s.save_note(plain, "Plain", Some(r#"{"blocks":[{"text":"Plain","style":"title"}]}"#), None).unwrap();
        s.save_note(colored, "Colored", Some(r#"{"blocks":[{"text":"Colored","colors":[[0,3,1]]}]}"#), None).unwrap();
        let notes = s.snapshot().unwrap().notes;
        assert!(notes.iter().find(|n| n.id == plain).unwrap().doc.is_none());
        assert!(notes.iter().find(|n| n.id == colored).unwrap().doc.is_some());
        assert!(s.note(plain).unwrap().unwrap().doc.is_some());
    }

    #[test]
    fn only_account_settings_move_the_sync_time() {
        let (mut s, _) = store();
        s.set_setting("pinnedCollapsed", &json!(true)).unwrap();
        assert!(!s.settings().unwrap().contains_key(SYNCED_CHANGED_AT));
        s.set_setting("theme", &json!("DARK")).unwrap();
        s.set_setting("theme", &json!("LIGHT")).unwrap();
        let settings = s.settings().unwrap();
        assert_eq!(settings["theme"], "LIGHT");
        assert_eq!(settings[SYNCED_CHANGED_AT], 100 * DAY + 1);
    }

    #[test]
    fn notes_survive_reopening_the_file() {
        let path = std::env::temp_dir().join(format!("notenest-{}.db", new_uid()));
        add(&mut Store::open(&path, Box::new(FakeProtect)).unwrap(), "Kept", 1);
        assert_eq!(Store::open(&path, Box::new(FakeProtect)).unwrap().snapshot().unwrap().notes[0].body, "Kept");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn a_database_from_the_first_version_gets_the_vault_table() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA_1).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        let mut s = Store::with(db, Box::new(FakeProtect), Box::new(system_clock)).unwrap();
        s.save_pin("1234").unwrap();
        assert!(s.vault_exists().unwrap());
    }

    fn with_pin() -> (Store, Arc<AtomicI64>) {
        let (mut s, now) = store();
        s.save_pin("1234").unwrap();
        (s, now)
    }

    fn stored(s: &Store, id: i64) -> String {
        s.db.query_row("SELECT body || coalesce(doc, '') FROM notes WHERE id = ?1", [id], |r| r.get(0)).unwrap()
    }

    fn bodies(notes: Vec<Note>) -> Vec<String> {
        notes.into_iter().map(|n| n.body).collect()
    }

    #[test]
    fn a_locked_note_is_sealed_and_only_in_the_locked_list() {
        let (mut s, _) = with_pin();
        let secret = add(&mut s, "Bank PIN\nsunflower", 1);
        add(&mut s, "Groceries", 1);
        s.close_vault();
        s.lock_note(secret).unwrap();

        assert!(is_sealed(&stored(&s, secret)) && !stored(&s, secret).contains("sunflower"));
        assert_eq!(bodies(s.snapshot().unwrap().notes), ["Groceries"]);
        assert!(matches!(s.locked_notes(), Err(Error::VaultClosed)));
        assert!(matches!(s.note(secret), Err(Error::VaultClosed)));

        assert_eq!(s.unlock_with_pin("1234").unwrap(), PinCheck::Right);
        assert_eq!(bodies(s.locked_notes().unwrap()), ["Bank PIN\nsunflower"]);
        s.unlock_note(secret).unwrap();
        assert_eq!(bodies(s.locked_notes().unwrap()), [""; 0]);
        assert_eq!(stored(&s, secret), "Bank PIN\nsunflower");
    }

    #[test]
    fn edits_to_a_locked_note_stay_sealed_and_need_the_vault_open() {
        let (mut s, now) = with_pin();
        let id = add(&mut s, "Diary", 1);
        s.lock_note(id).unwrap();
        now.fetch_add(DAY, Ordering::SeqCst);
        assert_eq!(s.save_note(id, "Diary", None, None).unwrap().unwrap().updated_at, 100 * DAY);
        s.save_note(id, "Diary\nToday", Some("{\"plain\":1}"), None).unwrap();
        assert!(!stored(&s, id).contains("Today") && !stored(&s, id).contains("plain"));

        s.close_vault();
        assert!(s.save_note(id, "Overwritten", None, None).is_err());
        assert!(s.discard_note(id).is_err());
        s.unlock_with_pin("1234").unwrap();
        let note = s.note(id).unwrap().unwrap();
        assert_eq!((note.body.as_str(), note.doc.as_deref()), ("Diary\nToday", Some("{\"plain\":1}")));
    }

    #[test]
    fn a_note_started_in_the_locked_list_is_sealed_from_its_first_save() {
        let (mut s, _) = with_pin();
        let new = NewNote { folder_id: 1, body: "Diary".into(), locked: true, ..Default::default() };
        let note = s.create_note(&new).unwrap().unwrap();
        assert_eq!(note.body, "Diary");
        assert!(is_sealed(&stored(&s, note.id)));
    }

    #[test]
    fn undoing_a_lock_puts_the_note_back_without_the_pin() {
        let (mut s, _) = with_pin();
        let id = add(&mut s, "Plan", 1);
        s.close_vault();
        let before = s.lock_note(id).unwrap().unwrap();
        s.undo_lock(id, before.body, before.doc).unwrap();
        assert_eq!(bodies(s.snapshot().unwrap().notes), ["Plan"]);
    }

    #[test]
    fn a_deleted_locked_note_hides_its_text_and_stays_locked_when_restored() {
        let (mut s, _) = with_pin();
        let id = add(&mut s, "Secret", 1);
        s.lock_note(id).unwrap();
        s.delete_note(id).unwrap();
        let listed = s.snapshot().unwrap().notes.remove(0);
        assert!(listed.locked && listed.body.is_empty());
        assert_eq!(s.note(id).unwrap().unwrap().body, "");
        s.save_note(id, "", None, None).unwrap();

        s.restore_note(id).unwrap();
        assert!(s.snapshot().unwrap().notes.is_empty());
        assert_eq!(bodies(s.locked_notes().unwrap()), ["Secret"]);
    }
}
