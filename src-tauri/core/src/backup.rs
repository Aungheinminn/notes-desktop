//! Backup files, in the Android app's format (Backup.kt), so either app restores the other's. In Google Drive the
//! locked notes are kept apart, still sealed, so either part can be saved without the other.

use std::collections::HashSet;
use std::io::{Read, Write};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::merge::{labels_of, named_rows, note_rows, restore, IncomingName, IncomingNote, Named, RestoreMode, RestoreSummary};
use crate::store::{Error, Result, Store};
use crate::sync::DEFAULT_FOLDER_UID;

pub(crate) const BACKUP_NAME: &str = "notes-backup.json.gz";
/// Where test builds of the Android app kept the backup before last; deleted on the next backup.
pub(crate) const PREVIOUS_NAME: &str = "notes-backup.prev.json.gz";
pub(crate) const LOCKED_NAME: &str = "locked-backup.json.gz";
const FORMAT: i64 = 2;
/// Only stops a damaged or hostile file from filling the memory.
const MAX_UNPACKED: u64 = 1 << 30;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BackupName {
    pub uid: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Backup {
    pub format: i64,
    pub exported_at: i64,
    /// Names the key pair that sealed the locked notes; None when there are none.
    #[serde(default)]
    pub vault_key_id: Option<String>,
    pub folders: Vec<BackupName>,
    pub labels: Vec<BackupName>,
    pub notes: Vec<IncomingNote>,
}

fn unique<T>(items: impl IntoIterator<Item = T>, uid: impl Fn(&T) -> &str) -> Vec<T> {
    let mut seen = HashSet::new();
    items.into_iter().filter(|i| seen.insert(uid(i).to_owned())).collect()
}

impl Backup {
    pub fn has_locked(&self) -> bool {
        self.notes.iter().any(|n| n.locked)
    }

    pub fn without_locked(&self) -> Backup {
        Backup { vault_key_id: None, notes: self.notes.iter().filter(|n| !n.locked).cloned().collect(), ..self.clone() }
    }

    /// The locked notes, with only the folders and labels they use.
    pub fn only_locked(&self) -> Backup {
        self.keep_notes(|n| n.locked)
    }

    pub fn keep_notes(&self, keep: impl Fn(&IncomingNote) -> bool) -> Backup {
        let notes: Vec<IncomingNote> = self.notes.iter().filter(|n| keep(n)).cloned().collect();
        let folders: HashSet<&str> = notes.iter().map(|n| n.folder.as_str()).collect();
        let labels: HashSet<&str> = notes.iter().flat_map(|n| n.labels.iter().map(String::as_str)).collect();
        Backup {
            format: FORMAT,
            exported_at: self.exported_at,
            vault_key_id: self.vault_key_id.clone().filter(|_| notes.iter().any(|n| n.locked)),
            folders: self.folders.iter().filter(|f| folders.contains(f.uid.as_str())).cloned().collect(),
            labels: self.labels.iter().filter(|l| labels.contains(l.uid.as_str())).cloned().collect(),
            notes,
        }
    }

    /// Both together. A note in both, because it was locked or unlocked between two saves, keeps its later copy.
    pub fn joined_with(self, other: Backup) -> Backup {
        let (newer, older) = if self.exported_at >= other.exported_at { (self, other) } else { (other, self) };
        let mut notes: Vec<IncomingNote> = newer.notes.into_iter().chain(older.notes).collect();
        notes.sort_by_key(|n| (std::cmp::Reverse(n.changed_at), !n.locked));
        Backup {
            format: FORMAT,
            exported_at: newer.exported_at,
            vault_key_id: newer.vault_key_id.or(older.vault_key_id),
            folders: unique(newer.folders.into_iter().chain(older.folders), |f| &f.uid),
            labels: unique(newer.labels.into_iter().chain(older.labels), |l| &l.uid),
            notes: unique(notes, |n| &n.uid),
        }
    }

    fn normalized(&self) -> Backup {
        let mut b = Backup { format: FORMAT, exported_at: 0, ..self.clone() };
        b.folders.sort_by(|a, b| a.uid.cmp(&b.uid));
        b.labels.sort_by(|a, b| a.uid.cmp(&b.uid));
        b.notes.sort_by(|a, b| a.uid.cmp(&b.uid));
        for n in &mut b.notes {
            n.labels.sort();
            n.priority = n.priority.filter(|p| *p);
            n.budget = n.budget.filter(|b| *b > 0);
        }
        b
    }

    /// True when the two differ at most in when they were made and in what order.
    pub fn has_same_content(&self, other: &Backup) -> bool {
        self.normalized() == other.normalized()
    }

    /// Stays the same until something in it changes.
    pub fn fingerprint(&self) -> Result<String> {
        let same = Backup { vault_key_id: None, ..self.normalized() };
        Ok(Sha256::digest(serde_json::to_vec(&same)?).iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(&serde_json::to_vec(self)?).and_then(|()| gzip.finish()).map_err(|e| Error::Backup(e.to_string()))
    }

    pub fn decode(bytes: &[u8]) -> Result<Backup> {
        let mut json = Vec::new();
        GzDecoder::new(bytes).take(MAX_UNPACKED).read_to_end(&mut json).map_err(|e| Error::Backup(e.to_string()))?;
        Backup::parse(&json)
    }

    fn parse(json: &[u8]) -> Result<Backup> {
        #[derive(Deserialize)]
        struct Format {
            format: i64,
        }
        let bad = |e: serde_json::Error| Error::Backup(e.to_string());
        // A newer app may have added things this one would silently drop, so it doesn't guess.
        if serde_json::from_slice::<Format>(json).map_err(bad)?.format > FORMAT {
            return Err(Error::Backup("made by a newer version".into()));
        }
        let backup: Backup = serde_json::from_slice(json).map_err(bad)?;
        Ok(Backup { format: FORMAT, vault_key_id: backup.vault_key_id.filter(|id| !id.is_empty()), ..backup })
    }
}

impl Store {
    /// Everything here. Locked notes go as stored, still sealed.
    pub(crate) fn backup(&self) -> Result<Backup> {
        let folders = named_rows(&self.db, Named::Folders)?;
        let labels = named_rows(&self.db, Named::Labels)?;
        let mut labels_of = labels_of(&self.db)?;
        let notes: Vec<IncomingNote> = note_rows(&self.db)?
            .into_iter()
            .map(|n| IncomingNote {
                folder: folders.iter().find(|f| f.id == n.folder_id).map_or_else(|| DEFAULT_FOLDER_UID.into(), |f| f.uid.clone()),
                labels: labels_of.remove(&n.id).unwrap_or_default().iter().filter_map(|id| labels.iter().find(|l| l.id == *id)).map(|l| l.uid.clone()).collect(),
                uid: n.uid,
                body: n.body,
                doc: n.doc,
                created_at: n.created_at,
                updated_at: n.updated_at,
                changed_at: n.changed_at,
                pinned: n.pinned,
                color: n.color,
                locked: n.locked,
                deleted_at: n.deleted_at,
                priority: Some(n.priority),
                budget: Some(n.budget),
            })
            .collect();
        let names = |rows: Vec<crate::merge::NamedRow>| rows.into_iter().map(|r| BackupName { uid: r.uid, name: r.name }).collect();
        Ok(Backup {
            format: FORMAT,
            exported_at: self.now(),
            vault_key_id: self.key_id()?.filter(|_| notes.iter().any(|n| n.locked)),
            folders: names(folders),
            labels: names(labels),
            notes,
        })
    }

    pub(crate) fn restore_backup(&mut self, backup: Backup, mode: RestoreMode, last_sync_at: i64, one_sided: &HashSet<String>) -> Result<RestoreSummary> {
        let names = |list: Vec<BackupName>| -> Vec<IncomingName> { list.into_iter().map(|n| IncomingName { uid: n.uid, name: n.name, changed_at: None }).collect() };
        let tx = self.db.transaction()?;
        let summary = restore(&tx, mode, &names(backup.folders), &names(backup.labels), backup.notes, last_sync_at, &HashSet::new(), one_sided)?;
        tx.commit()?;
        Ok(summary)
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::sync::tests::{Device, FakeServer};

    fn sample() -> Backup {
        let json = r#"{"format":2,"exportedAt":5000,"vaultKeyId":"abc","folders":[{"uid":"default","name":"Notes"},{"uid":"f1","name":"Work"}],"labels":[{"uid":"l1","name":"Home"}],
            "notes":[{"uid":"n1","folder":"f1","body":"Plan\nmore","doc":"{\"blocks\":[]}","createdAt":1,"updatedAt":2,"changedAt":3,"pinned":true,"color":4,"locked":false,"deletedAt":null,"labels":["l1"]},
            {"uid":"n2","folder":"default","body":"sealed1:x.y","doc":null,"createdAt":1,"updatedAt":2,"changedAt":9,"pinned":false,"color":0,"locked":true,"deletedAt":8,"labels":[],"priority":true,"budget":30000000}]}"#;
        Backup::parse(json.as_bytes()).unwrap()
    }

    #[test]
    fn everything_comes_back_from_the_file() {
        let b = sample();
        assert_eq!(Backup::decode(&b.encode().unwrap()).unwrap(), b);
        assert_eq!((b.notes[0].priority, b.notes[1].priority), (None, Some(true)));
        assert_eq!((b.notes[0].budget, b.notes[1].budget), (None, Some(30_000_000)));
        let json = serde_json::to_string(&b).unwrap();
        assert!(json.contains(r#""doc":null"#) && json.contains(r#""exportedAt":5000"#) && json.contains(r#""vaultKeyId":"abc""#));
        assert_eq!(Backup::parse(json.replace("\"format\":2", "\"format\":1").as_bytes()).unwrap(), b);
    }

    #[test]
    fn newer_and_foreign_files_are_refused() {
        let newer = serde_json::to_string(&sample()).unwrap().replace("\"format\":2", "\"format\":3");
        assert!(matches!(Backup::parse(newer.as_bytes()), Err(Error::Backup(_))));
        assert!(Backup::decode(b"not gzip").is_err() && Backup::parse(b"{\"format\":1}").is_err());
    }

    #[test]
    fn the_two_parts_join_back_into_the_whole() {
        let b = sample();
        let (open, locked) = (b.without_locked(), b.only_locked());
        assert_eq!((open.notes.len(), open.vault_key_id.is_none(), locked.folders.len()), (1, true, 1));
        assert!(open.clone().joined_with(locked.clone()).has_same_content(&b));

        let plain = IncomingNote { body: "Plain".into(), locked: false, changed_at: 10, ..b.notes[1].clone() };
        let open = Backup { notes: vec![plain.clone()], ..b };
        assert_eq!(open.joined_with(locked).notes, [plain]);
    }

    fn devices() -> (Device, Device) {
        let server = Rc::new(FakeServer::default());
        (Device::new(&server, 1_000), Device::new(&server, 1_000))
    }

    #[test]
    fn replacing_makes_this_pc_match_the_backup() {
        let (a, b) = devices();
        a.with(|s| s.create_folder("Work"));
        a.with(|s| s.rename_folder(1, "Mine"));
        a.add("From A");
        let gone = a.add("Trashed on A");
        a.with(|s| s.delete_note(gone));
        b.with(|s| s.create_folder("Only on B"));
        b.with(|s| s.create_label("Only on B"));
        b.add("Only on B");
        let backup = a.with(|s| s.backup());
        assert_eq!(b.with(|s| s.restore_backup(backup, RestoreMode::Replace, 0, &HashSet::new())), RestoreSummary { added: 2, updated: 0, conflicts: 0 });
        let now = b.with(|s| s.snapshot());
        assert_eq!(now.folders.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Mine", "Work"]);
        assert!(now.labels.is_empty());
        let mut bodies: Vec<_> = now.notes.iter().map(|n| (n.body.as_str(), n.deleted_at.is_some())).collect();
        bodies.sort();
        assert_eq!(bodies, [("From A", false), ("Trashed on A", true)]);
    }

    #[test]
    fn restoring_twice_adds_nothing_and_an_older_copy_undoes_nothing() {
        let (a, b) = devices();
        let id = a.add("Plan");
        let old = a.with(|s| s.backup());
        assert_eq!(b.with(|s| s.restore_backup(old.clone(), RestoreMode::Merge, 0, &HashSet::new())).added, 1);
        assert_eq!(b.with(|s| s.restore_backup(old.clone(), RestoreMode::Merge, 0, &HashSet::new())), RestoreSummary::default());
        a.at(2_000).with(|s| s.save_note(id, "Plan v2", None, None));
        assert_eq!(a.with(|s| s.restore_backup(old, RestoreMode::Merge, 1_500, &HashSet::new())), RestoreSummary::default());
        assert_eq!(a.with(|s| s.note(id)).unwrap().body, "Plan v2");
    }

    #[test]
    fn a_priority_mark_survives_a_backup_that_does_not_know_it() {
        let (a, _) = devices();
        let id = a.add("Wanted");
        a.with(|s| s.set_priority(id, true));
        let mut older = a.with(|s| s.backup());
        older.notes[0] = IncomingNote { body: "Edited".into(), changed_at: 9_000, priority: None, ..older.notes[0].clone() };
        a.with(|s| s.restore_backup(older, RestoreMode::Merge, 5_000, &HashSet::new()));
        let note = a.with(|s| s.note(id)).unwrap();
        assert_eq!((note.body.as_str(), note.priority), ("Edited", true));
    }

    #[test]
    fn a_budget_goes_with_a_backup_and_survives_one_that_does_not_know_it() {
        let (a, b) = devices();
        let id = a.add("Trip");
        let fresh = a.with(|s| s.backup());
        let mut older = fresh.clone();
        older.notes[0].budget = None;
        assert!(fresh.has_same_content(&older) && !serde_json::to_string(&older).unwrap().contains("budget"));
        assert_eq!(fresh.fingerprint().unwrap(), older.fingerprint().unwrap());

        a.with(|s| s.set_budget(id, 500));
        let backup = a.with(|s| s.backup());
        assert!(!backup.has_same_content(&fresh));
        b.with(|s| s.restore_backup(backup.clone(), RestoreMode::Replace, 0, &HashSet::new()));
        assert_eq!(b.with(|s| s.snapshot()).notes[0].budget, 500);

        older.notes[0] = IncomingNote { body: "Edited".into(), changed_at: 9_000, budget: None, ..backup.notes[0].clone() };
        a.with(|s| s.restore_backup(older, RestoreMode::Merge, 5_000, &HashSet::new()));
        let note = a.with(|s| s.note(id)).unwrap();
        assert_eq!((note.body.as_str(), note.budget), ("Edited", 500));
    }

    fn merge(d: &Device, backup: Backup, last_sync_at: i64) -> RestoreSummary {
        d.with(|s| s.restore_backup(backup, RestoreMode::Merge, last_sync_at, &HashSet::new()))
    }

    #[test]
    fn pinning_on_one_device_and_editing_on_the_other_adds_no_copy() {
        let (a, b) = devices();
        let id = a.add("Plan");
        merge(&b, a.with(|s| s.backup()), 0);
        let there = b.with(|s| s.snapshot()).notes[0].id;
        b.at(2_000).with(|s| s.save_note(there, "Plan from B", None, None));
        a.at(3_000).with(|s| s.set_pinned(id, true));
        a.with(|s| s.set_priority(id, true));
        a.with(|s| s.set_budget(id, 500));
        let label = a.with(|s| s.create_label("Home")).unwrap();
        a.with(|s| s.set_label(id, label, true));
        let (from_a, from_b) = (a.with(|s| s.backup()), b.with(|s| s.backup()));

        for (d, theirs) in [(&a, from_b), (&b, from_a)] {
            assert_eq!(merge(d, theirs, 1_000), RestoreSummary { added: 0, updated: 1, conflicts: 0 });
            let notes = d.with(|s| s.backup()).notes;
            assert_eq!((notes.len(), notes[0].body.as_str(), notes[0].updated_at, notes[0].changed_at), (1, "Plan from B", 2_000, 3_001));
            assert_eq!((notes[0].pinned, notes[0].priority, notes[0].budget, notes[0].labels.len()), (true, Some(true), Some(500), 1));
        }
    }

    #[test]
    fn versions_that_read_the_same_are_not_kept_as_two_notes() {
        let bold = r#"{"v":1,"blocks":[{"text":"Plan","marks":[[0,4,1]]}]}"#;
        let bold_too = r#"{"blocks":[{"marks":[[0,4,1]],"text":"Plan"}], "v":1}"#;
        for (body, doc, other, conflicts) in [("Plan\nsteps", None, ("Plan\nsteps \n\n", None), 0), ("Plan", Some(bold), ("Plan", Some(bold_too)), 0), ("Plan", None, ("Plan", Some(bold)), 1)] {
            let (a, _) = devices();
            let id = a.add(body);
            a.with(|s| s.save_note(id, body, doc, None));
            let old = a.with(|s| s.backup());
            a.at(2_000).with(|s| s.save_note(id, other.0, other.1, None));
            assert_eq!(merge(&a, old, 0), RestoreSummary { added: 0, updated: 0, conflicts });
            assert_eq!(a.with(|s| s.snapshot()).notes.len(), 1 + conflicts);
            assert_eq!(a.with(|s| s.note(id)).unwrap().body, other.0);
        }
    }

    #[test]
    fn a_locked_note_changed_on_both_sides_is_kept_twice_and_stays_sealed() {
        let (a, _) = devices();
        let id = a.add("Secret");
        a.with(|s| s.lock_note(id));
        let mut theirs = a.with(|s| s.backup());
        theirs.notes[0] = IncomingNote { body: "sealed1:x.y".into(), changed_at: 3_000, ..theirs.notes[0].clone() };
        a.at(2_000).with(|s| s.set_pinned(id, true));
        assert_eq!(merge(&a, theirs, 1_500).conflicts, 1);
        assert!(a.with(|s| s.backup()).notes.iter().all(|n| n.locked && n.body.starts_with("sealed1:")));
    }
}
