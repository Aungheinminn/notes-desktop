use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

const DEFAULT_FOLDER_ID: i64 = 1;
const DELETED_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const SCHEMA_VERSION: i64 = 1;

/// Settings that follow the account through server sync; the rest stay on this PC.
const SYNCED_SETTINGS: [&str; 7] = ["theme", "language", "sort", "groupByDate", "ruledLines", "noteColors", "textSize"];
const SYNCED_CHANGED_AT: &str = "syncedChangedAt";

/// `uid` names a row across devices, since `id` is only unique on one. `updatedAt` moves for text alone because
/// lists sort by it; `changedAt` moves for every change, which is what merging needs.
const SCHEMA: &str = "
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

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("database: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("these notes were saved by a newer version of Notenest")]
    NewerSchema,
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
    db: Connection,
    clock: Box<dyn Fn() -> i64 + Send>,
}

fn new_uid() -> String {
    Uuid::new_v4().simple().to_string()
}

fn system_clock() -> i64 {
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
        labels: labels.map(|ids| ids.split(',').filter_map(|id| id.parse().ok()).collect()).unwrap_or_default(),
    })
}

const NOTE_COLUMNS: &str = "n.id, n.folderId, n.body, n.createdAt, n.updatedAt, n.pinned, n.deletedAt, n.color, n.priority,
    (SELECT group_concat(labelId) FROM note_labels WHERE noteId = n.id) AS labelIds";
const LIST_DOC: &str = "CASE WHEN instr(n.doc, '\"colors\"') > 0 THEN n.doc END AS doc";

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Self::with(Connection::open(path)?, Box::new(system_clock))
    }

    fn with(mut db: Connection, clock: Box<dyn Fn() -> i64 + Send>) -> Result<Store> {
        db.pragma_update(None, "foreign_keys", true)?;
        db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(Error::NewerSchema);
        }
        if version == 0 {
            let tx = db.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }
        Ok(Store { db, clock })
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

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
        let notes = self
            .db
            .prepare(&format!("SELECT {NOTE_COLUMNS}, {LIST_DOC} FROM notes n WHERE n.locked = 0"))?
            .query_map([], note_from)?
            .collect::<rusqlite::Result<_>>()?;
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

    /// One note with its full doc.
    pub fn note(&self, id: i64) -> Result<Option<Note>> {
        let sql = format!("SELECT {NOTE_COLUMNS}, n.doc FROM notes n WHERE n.id = ?1 AND n.locked = 0");
        Ok(self.db.query_row(&sql, [id], note_from).optional()?)
    }

    fn listed(&self, id: i64) -> Result<Option<Note>> {
        let sql = format!("SELECT {NOTE_COLUMNS}, {LIST_DOC} FROM notes n WHERE n.id = ?1 AND n.locked = 0");
        Ok(self.db.query_row(&sql, [id], note_from).optional()?)
    }

    pub fn create_note(&mut self, new: &NewNote) -> Result<Option<Note>> {
        let now = self.now();
        let tx = self.db.transaction()?;
        // The folder may have been deleted while the note was still an unsaved draft.
        tx.execute(
            "INSERT INTO notes (folderId, body, doc, createdAt, updatedAt, changedAt, pinned, color, priority, uid)
             VALUES (coalesce((SELECT id FROM folders WHERE id = ?1), ?2), ?3, ?4, ?5, ?5, ?5, ?6, ?7, ?8, ?9)",
            params![new.folder_id, DEFAULT_FOLDER_ID, new.body, new.doc, now, new.pinned, new.color, new.priority, new_uid()],
        )?;
        let id = tx.last_insert_rowid();
        for label in &new.labels {
            attach(&tx, id, *label)?;
        }
        tx.commit()?;
        self.listed(id)
    }

    /// Leaves the dates alone when nothing changed, so opening a note doesn't move it to the top.
    pub fn save_note(&mut self, id: i64, body: &str, doc: Option<&str>) -> Result<Option<Note>> {
        self.db.execute(
            "UPDATE notes SET body = ?2, doc = ?3, updatedAt = ?4, changedAt = ?4
             WHERE id = ?1 AND locked = 0 AND (body != ?2 OR doc IS NOT ?3)",
            params![id, body, doc, self.now()],
        )?;
        self.listed(id)
    }

    /// For notes left empty, which skip Recently Deleted.
    pub fn discard_note(&mut self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM notes WHERE id = ?1 AND deletedAt IS NULL AND locked = 0", [id])?;
        Ok(())
    }

    pub fn set_pinned(&mut self, id: i64, pinned: bool) -> Result<()> {
        self.db.execute("UPDATE notes SET pinned = ?2, changedAt = ?3 WHERE id = ?1", params![id, pinned, self.now()])?;
        Ok(())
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

    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn store() -> (Store, Arc<AtomicI64>) {
        let now = Arc::new(AtomicI64::new(100 * DAY));
        let read = now.clone();
        (Store::with(Connection::open_in_memory().unwrap(), Box::new(move || read.load(Ordering::SeqCst))).unwrap(), now)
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
        let same = s.save_note(id, "Trip", None).unwrap().unwrap();
        assert_eq!(same.updated_at, 100 * DAY);
        let edited = s.save_note(id, "Trip\nPack", None).unwrap().unwrap();
        assert_eq!(edited.updated_at, 101 * DAY);
        assert_eq!(edited.created_at, 100 * DAY);
    }

    #[test]
    fn making_a_rich_note_plain_again_is_a_change() {
        let (mut s, now) = store();
        let id = add(&mut s, "Trip", 1);
        s.save_note(id, "Trip", Some("{}")).unwrap();
        now.fetch_add(DAY, Ordering::SeqCst);
        assert_eq!(s.save_note(id, "Trip", None).unwrap().unwrap().updated_at, 101 * DAY);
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
        s.save_note(plain, "Plain", Some(r#"{"blocks":[{"text":"Plain","style":"title"}]}"#)).unwrap();
        s.save_note(colored, "Colored", Some(r#"{"blocks":[{"text":"Colored","colors":[[0,3,1]]}]}"#)).unwrap();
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
        add(&mut Store::open(&path).unwrap(), "Kept", 1);
        assert_eq!(Store::open(&path).unwrap().snapshot().unwrap().notes[0].body, "Kept");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
