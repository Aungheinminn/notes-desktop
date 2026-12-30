//! Merging notes from another device, the same way the Android app's Backups.kt does.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};

use crate::richdoc::reads_the_same;
use crate::store::{new_uid, Result, DEFAULT_FOLDER_ID};

/// A whole row of `notes`, as stored.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NoteRow {
    pub id: i64,
    pub folder_id: i64,
    pub body: String,
    pub doc: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub changed_at: i64,
    pub pinned: bool,
    pub deleted_at: Option<i64>,
    pub color: i64,
    pub locked: bool,
    pub priority: bool,
    pub budget: i64,
    pub uid: String,
}

/// A folder or label.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NamedRow {
    pub id: i64,
    pub name: String,
    pub uid: String,
    pub changed_at: i64,
}

pub(crate) struct IncomingName {
    pub uid: String,
    pub name: String,
    /// When it was last named; None keeps the name here.
    pub changed_at: Option<i64>,
}

/// A note as stored, so a locked one stays sealed. `folder` and `labels` are uids. This is also how a note is written
/// in a backup file, which the Android app reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IncomingNote {
    pub uid: String,
    pub folder: String,
    pub body: String,
    pub doc: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    pub changed_at: i64,
    pub pinned: bool,
    pub color: i64,
    pub locked: bool,
    pub deleted_at: Option<i64>,
    pub labels: Vec<String>,
    /// None from an app version that didn't know priority notes, which keeps the mark here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<bool>,
    /// None from an app version that didn't know budgets, which keeps the one here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreMode {
    /// Keeps the notes here and adds or updates from the backup, newest change winning.
    Merge,
    /// Makes this PC match the backup exactly.
    Replace,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct RestoreSummary {
    pub added: usize,
    pub updated: usize,
    pub conflicts: usize,
}

fn note_row(r: &Row) -> rusqlite::Result<NoteRow> {
    Ok(NoteRow {
        id: r.get("id")?,
        folder_id: r.get("folderId")?,
        body: r.get("body")?,
        doc: r.get("doc")?,
        created_at: r.get("createdAt")?,
        updated_at: r.get("updatedAt")?,
        changed_at: r.get("changedAt")?,
        pinned: r.get("pinned")?,
        deleted_at: r.get("deletedAt")?,
        color: r.get("color")?,
        locked: r.get("locked")?,
        priority: r.get("priority")?,
        budget: r.get("budget")?,
        uid: r.get("uid")?,
    })
}

pub(crate) fn note_rows(db: &Connection) -> Result<Vec<NoteRow>> {
    Ok(db.prepare("SELECT * FROM notes ORDER BY id")?.query_map([], note_row)?.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone, Copy)]
pub(crate) enum Named {
    Folders,
    Labels,
}

impl Named {
    fn table(self) -> &'static str {
        match self {
            Named::Folders => "folders",
            Named::Labels => "labels",
        }
    }
}

pub(crate) fn named_rows(db: &Connection, kind: Named) -> Result<Vec<NamedRow>> {
    let read = |r: &Row| Ok(NamedRow { id: r.get(0)?, name: r.get(1)?, uid: r.get(2)?, changed_at: r.get(3)? });
    let sql = format!("SELECT id, name, uid, changedAt FROM {} ORDER BY id", kind.table());
    Ok(db.prepare(&sql)?.query_map([], read)?.collect::<rusqlite::Result<_>>()?)
}

/// Label ids by note id.
pub(crate) fn labels_of(db: &Connection) -> Result<HashMap<i64, Vec<i64>>> {
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut stmt = db.prepare("SELECT noteId, labelId FROM note_labels")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
        let (note, label) = row?;
        out.entry(note).or_default().push(label);
    }
    Ok(out)
}

fn insert(db: &Connection, n: &NoteRow, labels: &[i64]) -> Result<()> {
    db.execute(
        "INSERT INTO notes (folderId, body, doc, createdAt, updatedAt, changedAt, pinned, deletedAt, color, locked, priority, budget, uid)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![n.folder_id, n.body, n.doc, n.created_at, n.updated_at, n.changed_at, n.pinned, n.deleted_at, n.color, n.locked, n.priority, n.budget, n.uid],
    )?;
    put_labels(db, db.last_insert_rowid(), labels)
}

fn put_labels(db: &Connection, note: i64, labels: &[i64]) -> Result<()> {
    for label in labels {
        db.execute("INSERT OR IGNORE INTO note_labels (noteId, labelId) VALUES (?1, ?2)", [note, *label])?;
    }
    Ok(())
}

fn replace_labels(db: &Connection, note: i64, labels: &[i64]) -> Result<()> {
    db.execute("DELETE FROM note_labels WHERE noteId = ?1", [note])?;
    put_labels(db, note, labels)
}

/// Keeps a note's current text as a second note, before something else is written over it.
pub(crate) fn keep_copy(db: &Connection, id: i64) -> Result<()> {
    let note = db.query_row("SELECT * FROM notes WHERE id = ?1", [id], note_row)?;
    let labels = labels_of(db)?.remove(&id).unwrap_or_default();
    insert(db, &NoteRow { uid: new_uid(), ..note }, &labels)
}

/// Uids to the ids here. Matched by uid, then by name; one matched by name takes the incoming uid, so later merges
/// match it. `keep` are uids the server already knows, which a name match must never rename.
fn match_named(db: &Connection, kind: Named, incoming: &[IncomingName], rename: bool, keep: &HashSet<String>) -> Result<HashMap<String, i64>> {
    let table = kind.table();
    let local = named_rows(db, kind)?;
    let arriving: HashSet<&str> = incoming.iter().map(|i| i.uid.as_str()).collect();
    let mut ids: HashMap<String, i64> = HashMap::new();
    for item in incoming {
        let same_name = |l: &&NamedRow| {
            l.name.to_lowercase() == item.name.to_lowercase() && !arriving.contains(l.uid.as_str()) && !keep.contains(&l.uid) && !ids.values().any(|id| *id == l.id)
        };
        let Some(found) = local.iter().find(|l| l.uid == item.uid).or_else(|| local.iter().find(same_name)) else {
            db.execute(&format!("INSERT INTO {table} (name, uid, changedAt) VALUES (?1, ?2, ?3)"), params![item.name, item.uid, item.changed_at.unwrap_or(0)])?;
            ids.insert(item.uid.clone(), db.last_insert_rowid());
            continue;
        };
        if found.uid != item.uid {
            db.execute(&format!("UPDATE {table} SET uid = ?2 WHERE id = ?1"), params![found.id, item.uid])?;
        }
        if let Some(at) = item.changed_at.filter(|at| *at > found.changed_at) {
            db.execute(&format!("UPDATE {table} SET name = ?2, changedAt = ?3 WHERE id = ?1"), params![found.id, item.name, at])?;
        } else if rename && found.name != item.name {
            db.execute(&format!("UPDATE {table} SET name = ?2 WHERE id = ?1"), params![found.id, item.name])?;
        }
        ids.insert(item.uid.clone(), found.id);
    }
    Ok(ids)
}

fn same_text(a: &NoteRow, b: &NoteRow) -> bool {
    let (x, y) = ((a.body.as_str(), a.doc.as_deref()), (b.body.as_str(), b.doc.as_deref()));
    x == y || (!a.locked && !b.locked && reads_the_same(x, y))
}

/// Everything but the uid and labels.
fn update(db: &Connection, id: i64, n: &NoteRow) -> Result<()> {
    db.execute(
        "UPDATE notes SET folderId = ?2, body = ?3, doc = ?4, createdAt = ?5, updatedAt = ?6, changedAt = ?7, pinned = ?8, deletedAt = ?9,
         color = ?10, locked = ?11, priority = ?12, budget = ?13 WHERE id = ?1",
        params![id, n.folder_id, n.body, n.doc, n.created_at, n.updated_at, n.changed_at, n.pinned, n.deleted_at, n.color, n.locked, n.priority, n.budget],
    )?;
    Ok(())
}

/// Notes are matched by uid, and the copy changed last wins. If the text was edited in both since `last_sync_at`, the
/// losing text is kept as a separate note, so neither edit is lost. If one has the later text and the other a later
/// pin, color, folder or the like, the note gets both. Notes that arrive already in Recently Deleted and were never
/// here are skipped when merging. Replacing first empties what is here. `one_sided` are the uids of notes only one side
/// changed, where the later copy just wins.
pub(crate) fn restore(
    db: &Connection,
    mode: RestoreMode,
    folders: &[IncomingName],
    labels: &[IncomingName],
    notes: Vec<IncomingNote>,
    last_sync_at: i64,
    keep: &HashSet<String>,
    one_sided: &HashSet<String>,
) -> Result<RestoreSummary> {
    let replace = mode == RestoreMode::Replace;
    if replace {
        db.execute_batch(&format!("DELETE FROM notes; DELETE FROM labels; DELETE FROM folders WHERE id != {DEFAULT_FOLDER_ID};"))?;
    }
    let mut summary = RestoreSummary::default();
    let folder_ids = match_named(db, Named::Folders, folders, replace, keep)?;
    let label_ids = match_named(db, Named::Labels, labels, false, keep)?;
    let local: HashMap<String, NoteRow> = note_rows(db)?.into_iter().map(|n| (n.uid.clone(), n)).collect();
    for theirs in notes {
        let mine = local.get(&theirs.uid);
        let theirs_labels: Vec<i64> = theirs.labels.iter().filter_map(|l| label_ids.get(l).copied()).collect();
        let note = NoteRow {
            id: 0,
            folder_id: folder_ids.get(&theirs.folder).copied().unwrap_or(DEFAULT_FOLDER_ID),
            body: theirs.body,
            doc: theirs.doc,
            created_at: theirs.created_at,
            updated_at: theirs.updated_at,
            changed_at: theirs.changed_at,
            pinned: theirs.pinned,
            deleted_at: theirs.deleted_at,
            color: theirs.color,
            locked: theirs.locked,
            priority: theirs.priority.unwrap_or(mine.is_some_and(|m| m.priority)),
            budget: theirs.budget.unwrap_or(mine.map_or(0, |m| m.budget)).max(0),
            uid: theirs.uid,
        };
        let Some(mine) = mine else {
            if replace || note.deleted_at.is_none() {
                insert(db, &note, &theirs_labels)?;
                summary.added += 1;
            }
            continue;
        };
        if note.changed_at == mine.changed_at {
            continue;
        }
        let theirs_newer = note.changed_at > mine.changed_at;
        let texts_differ = !one_sided.contains(&note.uid) && mine.deleted_at.is_none() && note.deleted_at.is_none() && !same_text(mine, &note);
        // Sealed text changes when the note is locked or gets a new key, which `updated_at` doesn't show.
        let sealed = mine.locked || note.locked;
        let edited_at = |n: &NoteRow| if sealed { n.changed_at } else { n.updated_at };
        let both_edited = texts_differ && edited_at(mine) > last_sync_at && edited_at(&note) > last_sync_at;
        let theirs_later_text = note.updated_at > mine.updated_at;
        if texts_differ && !sealed && !both_edited && note.updated_at != mine.updated_at && theirs_later_text != theirs_newer {
            let (text, rest) = if theirs_later_text { (&note, mine) } else { (mine, &note) };
            // Newer than both, so every device takes the joined note over the copy it has.
            let changed_at = rest.changed_at + 1;
            update(db, mine.id, &NoteRow { body: text.body.clone(), doc: text.doc.clone(), updated_at: text.updated_at, changed_at, ..rest.clone() })?;
            if theirs_newer {
                replace_labels(db, mine.id, &theirs_labels)?;
            }
            summary.updated += 1;
            continue;
        }
        if both_edited {
            summary.conflicts += 1;
            if theirs_newer {
                keep_copy(db, mine.id)?;
            } else {
                insert(db, &NoteRow { uid: new_uid(), ..note.clone() }, &theirs_labels)?;
            }
        }
        if theirs_newer {
            update(db, mine.id, &note)?;
            replace_labels(db, mine.id, &theirs_labels)?;
            summary.updated += 1;
        }
    }
    Ok(summary)
}
