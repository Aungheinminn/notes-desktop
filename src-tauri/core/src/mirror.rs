//! A readable copy of the notes in My Drive, as in the Android app's DriveMirror.kt: a "Notes" folder, one folder in
//! it per app folder, and a `.txt` file per note named after its title. It only ever goes from the app to Drive;
//! restoring uses the hidden backup. Locked notes and Recently Deleted are left out.
//!
//! Every device on the account updates the same files, found through a list kept in the hidden folder. So names, texts
//! and hashes here have to come out exactly as on Android, or the two would keep rewriting each other's files.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::account::HttpError;
use crate::backup::Backup;
use crate::drive::Drive;
use crate::merge::IncomingNote;
use crate::sync::DEFAULT_FOLDER_UID;

const LIST_NAME: &str = "drive-mirror.json";
const ROOT_NAME: &str = "Notes";
const TEXT: &str = "text/plain; charset=UTF-8";
const JSON: &str = "application/json";
const README_NAME: &str = "Locked notes - read me.txt";
/// Android's own words: it says "phone" because both apps share the one file.
const README_TEXT: &str = "Your locked notes are backed up too, encrypted, in a hidden Notes app folder in this Google Drive. \
They don't show up here, so nobody can read them in Drive. To open them on another phone, sign in to Notes and enter your recovery key.\n\n\
လော့ခ်ချထားသော မှတ်စုများကိုလည်း ဤ Google Drive ထဲရှိ မမြင်ရသော Notes app ဖိုင်တွဲတွင် စာဝှက်၍ အရန်သိမ်းထားပါသည်။ \
ဤနေရာတွင် မပေါ်သောကြောင့် Drive ထဲတွင် မည်သူမျှ ဖတ်၍မရပါ။ အခြားဖုန်းတွင် ဖွင့်ရန် Notes သို့ အကောင့်ဝင်ပြီး သင့် ပြန်ဖွင့်ကုဒ်ကို ထည့်ပါ။\n";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    id: String,
    parent: String,
    name: String,
    hash: String,
}

/// Which Drive item belongs to which folder or note, by uid.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct List {
    #[serde(default)]
    format: i64,
    root: Option<String>,
    folders: BTreeMap<String, Entry>,
    notes: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    readme: Option<Entry>,
}

type Http<T> = std::result::Result<T, HttpError>;

/// A damaged list only costs a fresh copy, so it isn't worth stopping the backup over.
fn read_list(drive: &impl Drive) -> Http<Option<List>> {
    Ok(drive.read(LIST_NAME)?.and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

fn write_list(drive: &impl Drive, list: &List) -> Http<()> {
    let bytes = serde_json::to_vec(&List { format: 1, ..list.clone() }).map_err(|e| HttpError::Format(e.to_string()))?;
    drive.write(LIST_NAME, &bytes, JSON)
}

/// Returns whether anything in My Drive had to change.
pub(crate) fn sync_copy(drive: &impl Drive, backup: &Backup) -> Http<bool> {
    let stored = read_list(drive)?;
    let mut list = stored.clone().unwrap_or_default();
    let result = sync_into(&mut list, drive, backup);
    // Saved even after a failure part way, so the items made so far aren't made twice next time.
    let changed = stored.as_ref() != Some(&list);
    if changed {
        write_list(drive, &list)?;
    }
    result.map(|()| changed)
}

/// Deletes the readable copies of notes that are now locked, for good. Returns whether there were any.
pub(crate) fn remove_locked(drive: &impl Drive, uids: &HashSet<String>) -> Http<bool> {
    let Some(mut list) = read_list(drive)? else { return Ok(false) };
    let found: Vec<(String, String)> = list.notes.iter().filter(|(uid, _)| uids.contains(*uid)).map(|(uid, e)| (uid.clone(), e.id.clone())).collect();
    if found.is_empty() {
        return Ok(false);
    }
    let mut result = Ok(());
    for (uid, id) in found {
        result = drive.delete(&id);
        if result.is_err() {
            break;
        }
        list.notes.remove(&uid);
    }
    write_list(drive, &list)?;
    result.map(|()| true)
}

fn is_gone(e: &HttpError) -> bool {
    matches!(e, HttpError::Status { status: 404, .. })
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn sync_into(list: &mut List, drive: &impl Drive, backup: &Backup) -> Http<()> {
    let live = match &list.root {
        Some(id) => drive.is_live(id)?.then(|| id.clone()),
        None => None,
    };
    let root = match live {
        Some(id) => id,
        None => {
            list.folders.clear();
            list.notes.clear();
            let id = drive.create_folder(ROOT_NAME, None)?;
            list.root = Some(id.clone());
            id
        }
    };

    let mut folder_ids: HashMap<&str, String> = HashMap::new();
    for folder in &backup.folders {
        let known = list.folders.get(&folder.uid).cloned();
        let id = match &known {
            Some(k) if drive.is_live(&k.id)? => {
                if k.name != folder.name {
                    drive.update_metadata(&k.id, Some(&folder.name), None)?;
                }
                k.id.clone()
            }
            _ => {
                // Its files went to the trash with it, so they are made again in the new folder.
                if let Some(k) = &known {
                    list.notes.retain(|_, e| e.parent != k.id);
                }
                drive.create_folder(&folder.name, Some(&root))?
            }
        };
        if known.is_none_or(|k| k.id != id || k.name != folder.name) {
            list.folders.insert(folder.uid.clone(), Entry { id: id.clone(), parent: root.clone(), name: folder.name.clone(), hash: String::new() });
        }
        folder_ids.insert(&folder.uid, id);
    }

    let visible: Vec<&IncomingNote> = backup.notes.iter().filter(|n| !n.locked && n.deleted_at.is_none()).collect();
    let names = file_names(&visible);
    for note in &visible {
        let Some(parent) = folder_ids.get(note.folder.as_str()).or_else(|| folder_ids.get(DEFAULT_FOLDER_UID)).cloned() else { continue };
        let name = &names[note.uid.as_str()];
        let bytes = note.body.as_bytes();
        let hash = hash(bytes);
        let updated = match list.notes.get(&note.uid) {
            None => None,
            Some(known) => match update(drive, known, name, &parent, bytes, &hash) {
                Ok(()) => Some(known.id.clone()),
                Err(e) if is_gone(&e) => None,
                Err(e) => return Err(e),
            },
        };
        let id = match updated {
            Some(id) => id,
            None => drive.create_file(name, &parent, bytes, TEXT)?,
        };
        list.notes.insert(note.uid.clone(), Entry { id, parent, name: name.clone(), hash });
    }

    let keep: HashSet<&str> = visible.iter().map(|n| n.uid.as_str()).collect();
    let locked: HashSet<&str> = backup.notes.iter().filter(|n| n.locked).map(|n| n.uid.as_str()).collect();
    let dropped: Vec<String> = list.notes.keys().filter(|uid| !keep.contains(uid.as_str())).cloned().collect();
    for uid in dropped {
        if let Some(entry) = list.notes.remove(&uid) {
            // Drive's trash and its older file versions would keep a now-locked note readable.
            if locked.contains(uid.as_str()) {
                drive.delete(&entry.id)?;
            } else {
                drive.trash(&entry.id)?;
            }
        }
    }
    let folders: HashSet<&str> = backup.folders.iter().map(|f| f.uid.as_str()).collect();
    let dropped: Vec<String> = list.folders.keys().filter(|uid| !folders.contains(uid.as_str())).cloned().collect();
    for uid in dropped {
        if let Some(entry) = list.folders.remove(&uid) {
            drive.trash(&entry.id)?;
        }
    }
    sync_readme(list, drive, &root, !locked.is_empty())
}

fn update(drive: &impl Drive, known: &Entry, name: &str, parent: &str, bytes: &[u8], hash: &str) -> Http<()> {
    if known.hash != hash {
        drive.update_file(&known.id, bytes, TEXT)?;
    }
    if known.name != name || known.parent != parent || known.hash != hash {
        let moved = (known.parent != parent).then_some((known.parent.as_str(), parent));
        drive.update_metadata(&known.id, (known.name != name).then_some(name), moved)?;
    }
    Ok(())
}

/// Says where locked notes went, so their absence here doesn't read as lost notes. It names and counts none of them.
fn sync_readme(list: &mut List, drive: &impl Drive, root: &str, wanted: bool) -> Http<()> {
    let known = list.readme.take();
    if !wanted {
        return known.map_or(Ok(()), |e| drive.delete(&e.id));
    }
    let bytes = README_TEXT.as_bytes();
    let hash = hash(bytes);
    let refresh = |e: &Entry| -> Http<()> {
        if !drive.is_live(&e.id)? {
            drive.update_metadata(&e.id, None, None)?;
        }
        if e.hash != hash {
            drive.update_file(&e.id, bytes, TEXT)?;
        }
        Ok(())
    };
    let kept = match known.filter(|e| e.parent == root) {
        None => None,
        Some(e) => match refresh(&e) {
            Ok(()) => Some(e.id),
            Err(error) if is_gone(&error) => None,
            Err(error) => {
                list.readme = Some(e);
                return Err(error);
            }
        },
    };
    let id = match kept {
        Some(id) => id,
        None => drive.create_file(README_NAME, root, bytes, TEXT)?,
    };
    list.readme = Some(Entry { id, parent: root.into(), name: README_NAME.into(), hash });
    Ok(())
}

/// The longest title a file is named after, in UTF-16 units, which is how Android counts.
const MAX_NAME: usize = 80;

/// A title made safe to be a file name.
fn base_name(body: &str) -> String {
    let title = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let mut units = 0;
    let safe: String = title
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '-' } else { c })
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_NAME
        })
        .collect();
    let safe = safe.trim();
    if safe.is_empty() { "Untitled".into() } else { safe.into() }
}

/// Each note's file name: unique within its folder, oldest note first.
fn file_names<'a>(notes: &[&'a IncomingNote]) -> HashMap<&'a str, String> {
    let mut sorted = notes.to_vec();
    sorted.sort_by(|a, b| (a.created_at, &a.uid).cmp(&(b.created_at, &b.uid)));
    let mut used: HashSet<(&str, String)> = HashSet::new();
    let mut names = HashMap::new();
    for note in sorted {
        let base = base_name(&note.body);
        let mut name = base.clone();
        let mut n = 2;
        while !used.insert((&note.folder, name.to_lowercase())) {
            name = format!("{base} ({n})");
            n += 1;
        }
        names.insert(note.uid.as_str(), format!("{name}.txt"));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drive::tests::{FakeDrive, Pc};

    fn sync(pc: &Pc, drive: &FakeDrive) -> bool {
        let backup = pc.device.with(|s| s.backup());
        sync_copy(drive, &backup).unwrap()
    }

    fn readme() -> (String, String) {
        (format!("Notes/{README_NAME}"), README_TEXT.to_owned())
    }

    fn pair(path: &str, text: &str) -> (String, String) {
        (path.into(), text.into())
    }

    #[test]
    fn folders_and_notes_become_text_files() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        let d = &pc.device;
        let work = d.with(|s| s.create_folder("Work"));
        d.with(|s| s.create_folder("Empty"));
        d.add("Groceries\nmilk");
        d.add_in("Plan/draft\nsteps", work);
        let secret = d.add_in("Secret", work);
        d.with(|s| s.lock_note(secret));
        let old = d.add_in("Old", work);
        d.with(|s| s.delete_note(old));
        sync(&pc, &drive);
        assert_eq!(drive.visible(), BTreeMap::from([pair("Notes/Notes/Groceries.txt", "Groceries\nmilk"), pair("Notes/Work/Plan-draft.txt", "Plan/draft\nsteps"), readme()]));
        assert_eq!(drive.folder_names(), ["Empty", "Notes", "Notes", "Work"]);
    }

    #[test]
    fn same_titles_in_a_folder_get_numbered() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        pc.device.add("Plan\none");
        pc.device.at(2_000).add("plan\ntwo");
        sync(&pc, &drive);
        assert_eq!(drive.visible(), BTreeMap::from([pair("Notes/Notes/Plan.txt", "Plan\none"), pair("Notes/Notes/plan (2).txt", "plan\ntwo")]));
    }

    #[test]
    fn long_and_odd_titles_are_cut_the_way_android_cuts_them() {
        assert_eq!(base_name(&"a".repeat(100)), "a".repeat(80));
        assert_eq!(base_name("  \n  a:b*c?\u{7}  "), "a-b-c--");
        assert_eq!(base_name(&"🌻".repeat(50)), "🌻".repeat(40));
        assert_eq!((base_name("မှတ်စု"), base_name(" \n ")), ("မှတ်စု".into(), "Untitled".into()));
    }

    #[test]
    fn changes_are_followed_without_copies() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        let d = &pc.device;
        let work = d.with(|s| s.create_folder("Work"));
        let plan = d.add_in("Plan", work);
        let trip = d.add("Trip");
        let old = d.add("Old");
        sync(&pc, &drive);
        let before = drive.item_count();

        d.with(|s| s.save_note(plan, "Plan v2\nmore", None, None));
        d.with(|s| s.move_note(trip, work));
        d.with(|s| s.rename_folder(work, "Office"));
        d.with(|s| s.delete_note(old));
        assert!(sync(&pc, &drive));
        assert_eq!(drive.visible(), BTreeMap::from([pair("Notes/Office/Plan v2.txt", "Plan v2\nmore"), pair("Notes/Office/Trip.txt", "Trip")]));
        assert_eq!(drive.item_count(), before);
        drive.writes.set(0);
        assert!(!sync(&pc, &drive));
        assert_eq!(drive.writes.get(), 0);
    }

    #[test]
    fn locking_deletes_the_file_for_good_while_deleting_trashes_it() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        let d = &pc.device;
        let (secret, old) = (d.add("Secret"), d.add("Old"));
        sync(&pc, &drive);
        d.with(|s| s.lock_note(secret));
        d.with(|s| s.delete_note(old));
        sync(&pc, &drive);
        assert_eq!(drive.visible(), BTreeMap::from([readme()]));
        assert_eq!(drive.trashed_names(), ["Old.txt"]);
        assert!(!drive.has_item("Secret.txt"));
    }

    /// Checked against the Android app's own text.
    #[test]
    fn the_read_me_is_androids_to_the_byte() {
        assert_eq!(hash(README_TEXT.as_bytes()), "0f6c75c7080a69db00028fca00abc26f784187550a89c9c25f8f2d08d1aa2d1d");
    }

    #[test]
    fn the_read_me_is_there_only_while_there_are_locked_notes() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        let secret = pc.device.add("Secret");
        pc.device.with(|s| s.lock_note(secret));
        sync(&pc, &drive);
        drive.writes.set(0);
        sync(&pc, &drive);
        assert_eq!(drive.writes.get(), 0);
        drive.trash_named(README_NAME);
        sync(&pc, &drive);
        assert_eq!(drive.visible(), BTreeMap::from([readme()]));
        pc.device.with(|s| s.unlock_note(secret));
        sync(&pc, &drive);
        assert_eq!(drive.visible(), BTreeMap::from([pair("Notes/Notes/Secret.txt", "Secret")]));
        assert!(!drive.has_item(README_NAME));
    }

    #[test]
    fn what_was_deleted_in_drive_is_made_again() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        let plan = pc.device.add("Plan");
        sync(&pc, &drive);
        drive.erase_named("Plan.txt");
        pc.device.with(|s| s.save_note(plan, "Plan v2", None, None));
        sync(&pc, &drive);
        let wanted = BTreeMap::from([pair("Notes/Notes/Plan v2.txt", "Plan v2")]);
        assert_eq!(drive.visible(), wanted);
        drive.trash_root();
        sync(&pc, &drive);
        assert_eq!(drive.visible(), wanted);
    }

    /// The very list Android writes, so a PC joining a phone's Drive must leave every file alone.
    #[test]
    fn a_list_written_by_android_is_followed() {
        let (pc, drive) = (Pc::new(), FakeDrive::default());
        pc.device.add("Plan");
        let secret = pc.device.add("Secret");
        pc.device.with(|s| s.lock_note(secret));
        sync(&pc, &drive);
        let list: serde_json::Value = serde_json::from_slice(&drive.read(LIST_NAME).unwrap().unwrap()).unwrap();
        assert_eq!((&list["format"], list["root"].is_string(), list["readme"]["name"].as_str()), (&serde_json::json!(1), true, Some(README_NAME)));
        let note = list["notes"].as_object().unwrap().values().next().unwrap();
        assert_eq!(note["hash"], "fa8ed0bdabdd6bcb1c0746f1d3e15212f7f3439d74339fbaaf16c60c0a80fb8e");
        assert_eq!(note.as_object().unwrap().keys().collect::<Vec<_>>(), ["hash", "id", "name", "parent"]);
    }
}
