//! Expenses of a note, which live in Kashy, our money app for Windows. Its database is only ever read. Changes go
//! through files in its `inbox` folder, one operation each, which Kashy applies in name order and then removes.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::richdoc::{CHECKED, UNCHECKED};
use crate::store::{new_uid, system_clock, Result};

/// The first Kashy that reads the inbox.
const NEEDED_VERSION: [u32; 3] = [0, 2, 0];
/// The first version of its database with the note's columns.
const NEEDED_SCHEMA: i64 = 2;
const OPERATION: i64 = 1;
const BUSY_MS: u64 = 2_000;
/// The backend's limits, in characters. Kashy sets a file with a longer id aside.
const MAX_TITLE: usize = 200;
const MAX_ID: usize = 64;

fn new_enough(version: &str) -> bool {
    let mut parts = version.split(['.', '-', '+']).map(|part| part.trim().parse::<u32>().unwrap_or(0));
    let found: [u32; 3] = std::array::from_fn(|_| parts.next().unwrap_or(0));
    found >= NEEDED_VERSION
}

/// Kashy's program, from what its installer wrote down, when it is there and can take expenses. The folder comes in
/// quotes.
pub fn program_in(install_location: &str, version: &str) -> Option<PathBuf> {
    let program = Path::new(install_location.trim().trim_matches('"')).join("kashy.exe");
    (new_enough(version) && program.is_file()).then_some(program)
}

/// A note's title, as Kashy shows it under the note's payments.
pub(crate) fn title_of(body: &str) -> String {
    let title = body.lines().map(|l| l.strip_prefix(UNCHECKED).or(l.strip_prefix(CHECKED)).unwrap_or(l).trim()).find(|l| !l.is_empty());
    title.unwrap_or_default().chars().filter(|c| *c != '\0').take(MAX_TITLE).collect::<String>().trim_end().to_owned()
}

/// A wallet in kyat.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Wallet {
    pub uid: String,
    pub name: String,
    /// Whether Kashy is on it.
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Payment {
    pub uid: String,
    pub name: String,
    /// In hundredths of a kyat.
    pub amount: i64,
    pub wallet_uid: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Spending {
    pub wallets: Vec<Wallet>,
    /// Oldest first.
    pub payments: Vec<Payment>,
}

/// What the expense form holds. Without a `uid` it is a new payment, made now.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPayment {
    pub uid: Option<String>,
    pub name: String,
    pub amount: i64,
    pub wallet_uid: String,
    pub timestamp: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum Operation {
    Save { uid: String, amount: i64, name: String, note_uid: String, note_title: String, wallet_uid: String, timestamp: i64 },
    Delete { uid: String },
    Title { note_uid: String, note_title: String },
}

#[derive(Serialize, Deserialize)]
struct InboxFile {
    v: i64,
    #[serde(flatten)]
    operation: Operation,
    at: i64,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains('\0') && id.chars().count() <= MAX_ID
}

impl Operation {
    /// Whether Kashy takes it.
    fn is_valid(&self) -> bool {
        match self {
            Operation::Save { uid, amount, note_uid, .. } => valid_id(uid) && valid_id(note_uid) && *amount > 0,
            Operation::Delete { uid } => valid_id(uid),
            Operation::Title { note_uid, .. } => valid_id(note_uid),
        }
    }
}

/// An entry of one note, whatever Kashy shows of it.
struct Row {
    payment: Payment,
    note_title: String,
    /// Not in Recently deleted, and money going out of a kyat wallet.
    counts: bool,
}

struct Contents {
    wallets: Vec<Wallet>,
    rows: Vec<Row>,
    /// The name of the inbox file Kashy applied last, which it may not have been able to remove yet.
    applied: Option<String>,
}

/// Before Kashy has made its file, or while it is one from before notes had payments.
fn untouched() -> Contents {
    Contents { wallets: vec![Wallet { uid: "default".into(), name: "Cash".into(), selected: true }], rows: Vec::new(), applied: None }
}

pub struct Kashy {
    folder: PathBuf,
}

impl Kashy {
    /// `folder` is where Kashy keeps its data.
    pub fn new(folder: impl Into<PathBuf>) -> Kashy {
        Kashy { folder: folder.into() }
    }

    fn inbox(&self) -> PathBuf {
        self.folder.join("inbox")
    }

    pub fn spending(&self, note_uid: &str) -> Result<Spending> {
        let Contents { wallets, rows, .. } = self.contents(note_uid)?;
        let mut payments: Vec<Payment> = rows.into_iter().filter(|r| r.counts).map(|r| r.payment).collect();
        payments.sort_by_key(|p| p.timestamp);
        Ok(Spending { wallets, payments })
    }

    pub fn wallets(&self) -> Result<Vec<Wallet>> {
        Ok(read_database(&self.folder.join("kashy.db"), "")?.wallets)
    }

    /// Returns its uid.
    pub fn save(&self, note_uid: &str, note_title: &str, payment: &NewPayment) -> Result<String> {
        let uid = payment.uid.clone().unwrap_or_else(new_uid);
        self.write(Operation::Save {
            uid: uid.clone(),
            amount: payment.amount,
            name: payment.name.replace('\0', "").trim().to_owned(),
            note_uid: note_uid.to_owned(),
            note_title: note_title.to_owned(),
            wallet_uid: payment.wallet_uid.clone(),
            timestamp: payment.timestamp.unwrap_or_else(system_clock),
        })?;
        Ok(uid)
    }

    pub fn delete(&self, uid: &str) -> Result<()> {
        self.write(Operation::Delete { uid: uid.to_owned() })
    }

    /// Changes the note's name on its payments, also those in Recently deleted. False when none needed it.
    pub fn rename_note(&self, note_uid: &str, note_title: &str) -> Result<bool> {
        if self.contents(note_uid)?.rows.iter().all(|r| r.note_title == note_title) {
            return Ok(false);
        }
        self.write(Operation::Title { note_uid: note_uid.to_owned(), note_title: note_title.to_owned() })?;
        Ok(true)
    }

    /// What waits in the inbox is read before the database: an operation Kashy applies in between is then in both, and
    /// applying it twice changes nothing.
    fn contents(&self, note_uid: &str) -> Result<Contents> {
        let waiting = self.waiting()?;
        let mut contents = read_database(&self.folder.join("kashy.db"), note_uid)?;
        for (name, operation) in waiting {
            if contents.applied.as_ref() != Some(&name) {
                apply(&mut contents, operation, note_uid);
            }
        }
        Ok(contents)
    }

    fn waiting(&self) -> Result<Vec<(String, Operation)>> {
        let files = match fs::read_dir(self.inbox()) {
            Ok(files) => files.collect::<std::io::Result<Vec<_>>>()?,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut paths: Vec<PathBuf> = files.into_iter().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        paths.sort();
        let mut out = Vec::new();
        for path in paths {
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                // Kashy has just taken it. Windows refuses access to a file that is on its way out.
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::PermissionDenied) => continue,
                Err(e) => return Err(e.into()),
            };
            let file = serde_json::from_slice::<InboxFile>(&bytes).ok().filter(|f| f.v == OPERATION && f.operation.is_valid());
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            out.extend(file.map(|f| (name, f.operation)));
        }
        Ok(out)
    }

    fn write(&self, operation: Operation) -> Result<()> {
        if !operation.is_valid() {
            return Err(std::io::Error::from(ErrorKind::InvalidInput).into());
        }
        let folder = self.inbox();
        fs::create_dir_all(&folder)?;
        let (at, sequence) = next_name(system_clock());
        let random = &Uuid::new_v4().simple().to_string()[..12];
        let name = format!("{at:013}-{sequence:04}-{random}");
        let unfinished = folder.join(format!("{name}.tmp"));
        let written = write_whole(&unfinished, &serde_json::to_vec(&InboxFile { v: OPERATION, operation, at })?)
            .and_then(|()| fs::rename(&unfinished, folder.join(format!("{name}.json"))));
        if written.is_err() {
            let _ = fs::remove_file(&unfinished);
        }
        Ok(written?)
    }
}

fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Later than every name before it, also within one millisecond or when the clock is set back.
fn next_name(now: i64) -> (i64, u16) {
    static LAST: Mutex<(i64, u16)> = Mutex::new((0, 0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = match *last {
        (at, _) if now > at => (now, 0),
        (at, 9_999) => (at + 1, 0),
        (at, sequence) => (at, sequence + 1),
    };
    *last
}

fn read_database(path: &Path, note_uid: &str) -> Result<Contents> {
    if !path.try_exists()? {
        return Ok(untouched());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    db.busy_timeout(Duration::from_millis(BUSY_MS))?;
    // One moment of the database for everything below.
    let db = db.unchecked_transaction()?;
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < NEEDED_SCHEMA {
        return Ok(untouched());
    }
    let setting = |key: &str| db.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get::<_, String>(0)).optional();
    let selected: Option<i64> = setting("walletId")?.and_then(|id| serde_json::from_str(&id).ok());
    let applied: Option<String> = setting("inboxLast")?.and_then(|name| serde_json::from_str(&name).ok());
    let wallets = db
        .prepare("SELECT id, uid, name FROM wallets WHERE currency = 'MMK' ORDER BY id")?
        .query_map([], |r| Ok(Wallet { selected: selected == Some(r.get(0)?), uid: r.get(1)?, name: r.get(2)? }))?
        .collect::<rusqlite::Result<_>>()?;
    let rows = db
        .prepare(
            "SELECT e.uid, e.note, e.amount, w.uid, e.timestamp, e.noteTitle, e.deletedAt IS NULL AND e.type = 'OUT' AND w.currency = 'MMK'
             FROM entries e JOIN wallets w ON w.id = e.walletId WHERE e.noteUid = ?1 ORDER BY e.timestamp, e.id",
        )?
        .query_map([note_uid], |r| {
            let payment = Payment { uid: r.get(0)?, name: r.get(1)?, amount: r.get(2)?, wallet_uid: r.get(3)?, timestamp: r.get(4)? };
            Ok(Row { payment, note_title: r.get(5)?, counts: r.get(6)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Contents { wallets, rows, applied })
}

/// Does to what was read what Kashy will do to its database.
fn apply(contents: &mut Contents, operation: Operation, note: &str) {
    let Contents { wallets, rows, .. } = contents;
    match operation {
        Operation::Save { uid, amount, name, note_uid, note_title, wallet_uid, timestamp } => {
            let current = rows.iter().find(|r| r.payment.uid == uid).map(|r| r.payment.wallet_uid.as_str());
            let with_uid = |uid: Option<&str>| wallets.iter().find(|w| Some(w.uid.as_str()) == uid);
            let known = with_uid(Some(&wallet_uid)).or(with_uid(current)).or(wallets.iter().find(|w| w.selected)).or(wallets.first());
            let Some(wallet_uid) = known.map(|w| w.uid.clone()) else { return };
            if let Some(row) = rows.iter_mut().find(|r| r.payment.uid == uid) {
                row.payment = Payment { name, amount, wallet_uid, ..row.payment.clone() };
            } else if note_uid == note {
                rows.push(Row { payment: Payment { uid, name, amount, wallet_uid, timestamp }, note_title, counts: true });
            }
        }
        Operation::Delete { uid } => {
            for row in rows.iter_mut().filter(|r| r.payment.uid == uid) {
                row.counts = false;
            }
        }
        Operation::Title { note_uid, note_title } if note_uid == note => {
            for row in rows {
                row.note_title.clone_from(&note_title);
            }
        }
        Operation::Title { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::params;
    use serde_json::{json, Value};

    use super::*;

    /// A data folder that goes away with the test.
    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Folder {
            let path = std::env::temp_dir().join(format!("notenest-kashy-{}", new_uid()));
            fs::create_dir_all(&path).unwrap();
            Folder(path)
        }
        fn kashy(&self) -> Kashy {
            Kashy::new(&self.0)
        }
        /// As Kashy's own store.rs makes it, with one entry of the note `n1` in each state that matters.
        fn database(&self) -> Connection {
            let db = Connection::open(self.0.join("kashy.db")).unwrap();
            db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(())).unwrap();
            db.execute_batch(
                "CREATE TABLE wallets (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, emoji TEXT NOT NULL, currency TEXT NOT NULL, uid TEXT NOT NULL UNIQUE, changedAt INTEGER NOT NULL);
                 CREATE TABLE entries (id INTEGER PRIMARY KEY AUTOINCREMENT, walletId INTEGER NOT NULL REFERENCES wallets(id) ON DELETE CASCADE, type TEXT NOT NULL, amount INTEGER NOT NULL,
                     note TEXT NOT NULL, timestamp INTEGER NOT NULL, history TEXT NOT NULL DEFAULT '[]', deletedAt INTEGER, uid TEXT NOT NULL UNIQUE, changedAt INTEGER NOT NULL,
                     noteUid TEXT NOT NULL DEFAULT '', noteTitle TEXT NOT NULL DEFAULT '');
                 CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO wallets VALUES (1, 'Dollars', '', 'USD', 'default', 0), (2, 'Bank', '', 'MMK', 'w-bank', 0), (3, 'Cash', '', 'MMK', 'w-cash', 0);
                 INSERT INTO settings VALUES ('walletId', '3'), ('theme', '\"DARK\"');
                 PRAGMA user_version = 2;",
            )
            .unwrap();
            let add = |uid: &str, wallet: i64, kind: &str, name: &str, amount: i64, at: i64, deleted: Option<i64>, note: &str| {
                db.execute(
                    "INSERT INTO entries (walletId, type, amount, note, timestamp, deletedAt, uid, changedAt, noteUid, noteTitle) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, 'Bagan')",
                    params![wallet, kind, amount, name, at, deleted, uid, note],
                )
                .unwrap();
            };
            add("bus", 2, "OUT", "Bus", 4_000_000, 20, None, "n1");
            add("hotel", 3, "OUT", "Hotel", 8_000_000, 10, None, "n1");
            add("gone", 3, "OUT", "Taxi", 1, 5, Some(9), "n1");
            add("refund", 3, "IN", "Refund", 1, 5, None, "n1");
            add("visa", 1, "OUT", "Visa", 1, 5, None, "n1");
            add("other", 3, "OUT", "Milk", 1, 5, None, "n2");
            add("plain", 3, "OUT", "Rent", 1, 5, None, "");
            db
        }
        fn put(&self, name: &str, text: &str) {
            fs::create_dir_all(self.0.join("inbox")).unwrap();
            fs::write(self.0.join("inbox").join(name), text).unwrap();
        }
        fn files(&self) -> Vec<(String, Value)> {
            let mut out: Vec<_> = fs::read_dir(self.0.join("inbox"))
                .unwrap()
                .map(|f| f.unwrap().path())
                .map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), serde_json::from_slice(&fs::read(p).unwrap()).unwrap()))
                .collect();
            out.sort_by(|a, b| a.0.cmp(&b.0));
            out
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn new(name: &str, amount: i64) -> NewPayment {
        NewPayment { uid: None, name: name.into(), amount, wallet_uid: "w-cash".into(), timestamp: None }
    }

    fn names(s: &Spending) -> Vec<(&str, i64)> {
        s.payments.iter().map(|p| (p.name.as_str(), p.amount)).collect()
    }

    #[test]
    fn only_a_kashy_with_an_inbox_will_do() {
        for (version, good) in [("0.2.0", true), ("0.2.1", true), ("1.0", true), ("0.10.0", true), ("0.1.2", false), ("0.1.99", false), ("", false), ("x", false)] {
            assert_eq!(new_enough(version), good, "{version}");
        }
    }

    #[test]
    fn kashy_is_found_where_its_installer_says() {
        let folder = Folder::new();
        let quoted = format!("\"{}\"", folder.0.display());
        assert_eq!(program_in(&quoted, "0.2.0"), None);
        fs::write(folder.0.join("kashy.exe"), "").unwrap();
        assert_eq!(program_in(&quoted, "0.2.0"), Some(folder.0.join("kashy.exe")));
        assert_eq!(program_in(&folder.0.display().to_string(), "0.2.0"), Some(folder.0.join("kashy.exe")));
        assert_eq!(program_in(&quoted, "0.1.2"), None);
    }

    #[test]
    fn a_title_is_the_first_line_with_text_and_not_too_long() {
        assert_eq!(title_of(" \n☑  Pack \nMilk"), "Pack");
        assert_eq!(title_of("☐ \nMilk"), "Milk");
        assert_eq!(title_of(""), "");
        assert_eq!(title_of("a\0b"), "ab");
        assert_eq!(title_of(&"က".repeat(300)).chars().count(), 200);
    }

    #[test]
    fn before_kashy_has_a_file_there_is_one_wallet_and_nothing_paid() {
        let folder = Folder::new();
        let cash = Spending { wallets: vec![Wallet { uid: "default".into(), name: "Cash".into(), selected: true }], payments: vec![] };
        assert_eq!(folder.kashy().spending("n1").unwrap(), cash);
        assert!(!folder.0.join("kashy.db").exists() && !folder.0.join("inbox").exists());
        assert_eq!(folder.kashy().wallets().unwrap(), cash.wallets);
        assert_eq!(Kashy::new(folder.0.join("nowhere")).spending("n1").unwrap(), cash);

        let db = folder.database();
        db.pragma_update(None, "user_version", 1).unwrap();
        assert_eq!(folder.kashy().spending("n1").unwrap(), cash);
        folder.kashy().save("n1", "Bagan", &NewPayment { wallet_uid: "default".into(), ..new("Food", 500) }).unwrap();
        assert_eq!(names(&folder.kashy().spending("n1").unwrap()), [("Food", 500)]);
    }

    #[test]
    fn it_reads_the_notes_own_kyat_expenses_oldest_first() {
        let folder = Folder::new();
        let _open = folder.database();
        let s = folder.kashy().spending("n1").unwrap();
        assert_eq!(names(&s), [("Hotel", 8_000_000), ("Bus", 4_000_000)]);
        assert_eq!(s.wallets.iter().map(|w| (w.uid.as_str(), w.selected)).collect::<Vec<_>>(), [("w-bank", false), ("w-cash", true)]);
    }

    #[test]
    fn a_database_kashy_has_closed_can_be_read_and_never_written() {
        let folder = Folder::new();
        drop(folder.database());
        assert_eq!(folder.kashy().spending("n1").unwrap().payments.len(), 2);
        let db = Connection::open_with_flags(folder.0.join("kashy.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert!(db.execute("DELETE FROM entries", []).is_err());
    }

    #[test]
    fn a_write_to_kashys_database_in_progress_does_not_get_in_the_way() {
        let folder = Folder::new();
        let mut db = folder.database();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).unwrap();
        tx.execute("DELETE FROM entries", []).unwrap();
        assert_eq!(folder.kashy().spending("n1").unwrap().payments.len(), 2);
    }

    #[test]
    fn operations_have_the_agreed_shape_and_their_names_keep_the_order() {
        let folder = Folder::new();
        let kashy = folder.kashy();
        let uid = kashy.save("n1", "Bagan trip", &NewPayment { timestamp: Some(77), ..new(" Food\0 ", 1_500_000) }).unwrap();
        for _ in 0..30 {
            kashy.delete(&uid).unwrap();
        }
        folder.database();
        assert!(kashy.rename_note("n1", "Bagan!").unwrap());

        let files = folder.files();
        assert_eq!(files.len(), 32);
        for (name, body) in &files {
            let parts: Vec<&str> = name.strip_suffix(".json").unwrap().split('-').collect();
            assert_eq!((parts.len(), parts[0].len(), parts[1].len()), (3, 13, 4));
            assert!(parts[2].chars().all(|c| c.is_ascii_hexdigit()) && body["at"].is_i64());
        }
        let shown = |mut body: Value| {
            body.as_object_mut().unwrap().remove("at");
            body
        };
        let save = json!({"v":1,"op":"save","uid":uid,"amount":1_500_000,"name":"Food","noteUid":"n1","noteTitle":"Bagan trip","walletUid":"w-cash","timestamp":77});
        assert_eq!(shown(files[0].1.clone()), save);
        assert_eq!(shown(files[1].1.clone()), json!({"v":1,"op":"delete","uid":uid}));
        assert_eq!(shown(files[31].1.clone()), json!({"v":1,"op":"title","noteUid":"n1","noteTitle":"Bagan!"}));
    }

    #[test]
    fn names_go_up_even_when_the_clock_goes_back() {
        let far = 9_000_000_000_000;
        let first = next_name(far);
        let rest: Vec<_> = (0..10_001).map(|_| next_name(5)).collect();
        assert!(first < rest[0] && rest.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn what_waits_in_the_inbox_counts_before_kashy_has_taken_it() {
        let folder = Folder::new();
        let _open = folder.database();
        let kashy = folder.kashy();
        let food = kashy.save("n1", "Bagan", &new("Food", 1_500_000)).unwrap();
        kashy.save("n2", "Else", &new("Not this note", 1)).unwrap();
        kashy.save("n1", "Bagan", &NewPayment { uid: Some("hotel".into()), wallet_uid: "w-bank".into(), ..new("Hotel Bagan", 9_000_000) }).unwrap();
        kashy.delete("bus").unwrap();
        // Editing something already in Recently deleted doesn't bring it back.
        kashy.save("n1", "Bagan", &NewPayment { uid: Some("gone".into()), ..new("Taxi", 5) }).unwrap();
        let s = kashy.spending("n1").unwrap();
        assert_eq!(names(&s), [("Hotel Bagan", 9_000_000), ("Food", 1_500_000)]);
        assert_eq!((s.payments[0].timestamp, s.payments[0].wallet_uid.as_str(), s.payments[1].uid.as_str()), (10, "w-bank", food.as_str()));

        kashy.delete(&food).unwrap();
        assert_eq!(names(&kashy.spending("n1").unwrap()), [("Hotel Bagan", 9_000_000)]);
    }

    #[test]
    fn one_that_kashy_took_meanwhile_is_not_counted_twice() {
        let folder = Folder::new();
        let _open = folder.database();
        let again = NewPayment { uid: Some("hotel".into()), ..new("Hotel", 8_000_000) };
        folder.kashy().save("n1", "Bagan", &again).unwrap();
        assert_eq!(names(&folder.kashy().spending("n1").unwrap()), [("Hotel", 8_000_000), ("Bus", 4_000_000)]);
    }

    #[test]
    fn an_unknown_wallet_becomes_the_selected_one_and_without_one_the_payment_is_dropped() {
        let folder = Folder::new();
        let db = folder.database();
        let kashy = folder.kashy();
        kashy.save("n1", "", &NewPayment { wallet_uid: "nope".into(), ..new("Food", 5) }).unwrap();
        assert_eq!(kashy.spending("n1").unwrap().payments[2].wallet_uid, "w-cash");
        kashy.save("n1", "", &NewPayment { uid: Some("bus".into()), wallet_uid: "nope".into(), ..new("Bus", 5) }).unwrap();
        assert_eq!(kashy.spending("n1").unwrap().payments[1].wallet_uid, "w-bank");
        db.execute_batch("DELETE FROM entries; UPDATE wallets SET currency = 'USD';").unwrap();
        assert_eq!(kashy.spending("n1").unwrap(), Spending::default());
    }

    #[test]
    fn broken_unfinished_and_unknown_files_are_left_alone() {
        let folder = Folder::new();
        let _open = folder.database();
        let good = r#"{"v":1,"op":"delete","uid":"bus","at":1}"#;
        folder.put("1.json", "not json");
        folder.put("2.json", r#"{"v":1,"op":"burn","uid":"bus","at":1}"#);
        folder.put("3.json", r#"{"v":2,"op":"delete","uid":"bus","at":1}"#);
        folder.put("4.json", r#"{"v":1,"op":"save","uid":"x","amount":0,"name":"","noteUid":"n1","noteTitle":"","walletUid":"w-cash","timestamp":1,"at":1}"#);
        folder.put("5.tmp", good);
        folder.put("6.bad", good);
        assert_eq!(folder.kashy().spending("n1").unwrap().payments.len(), 2);
        folder.put("7.json", good);
        assert_eq!(folder.kashy().spending("n1").unwrap().payments.len(), 1);
    }

    #[test]
    fn a_file_kashy_applied_but_could_not_remove_is_passed_over() {
        let folder = Folder::new();
        let db = folder.database();
        folder.put("1.json", r#"{"v":1,"op":"delete","uid":"bus","at":1}"#);
        db.execute("INSERT INTO settings VALUES ('inboxLast', '\"1.json\"')", []).unwrap();
        assert_eq!(folder.kashy().spending("n1").unwrap().payments.len(), 2);
    }

    #[test]
    fn what_kashy_would_set_aside_is_never_written() {
        let folder = Folder::new();
        let kashy = folder.kashy();
        assert!(kashy.save("n1", "", &new("Food", 0)).is_err());
        assert!(kashy.save(&"n".repeat(65), "", &new("Food", 5)).is_err());
        assert!(kashy.save("", "", &new("Food", 5)).is_err() && kashy.delete("").is_err());
        assert!(!folder.0.join("inbox").exists());
    }

    #[test]
    fn a_name_reaches_payments_still_in_the_inbox_and_later_ones_keep_theirs() {
        let folder = Folder::new();
        let kashy = folder.kashy();
        kashy.save("n1", "Bagan", &new("Food", 5)).unwrap();
        assert!(kashy.rename_note("n1", "").unwrap());
        assert!(!kashy.rename_note("n1", "").unwrap());
        kashy.save("n1", "Bagan again", &new("Bus", 5)).unwrap();
        assert!(kashy.rename_note("n1", "Bagan again").unwrap());
        assert_eq!(folder.files().len(), 4);
    }

    #[test]
    fn a_new_name_is_only_sent_when_a_payment_has_another() {
        let folder = Folder::new();
        let db = folder.database();
        let kashy = folder.kashy();
        assert!(!kashy.rename_note("n1", "Bagan").unwrap() && !kashy.rename_note("n9", "New").unwrap());
        assert!(!folder.0.join("inbox").exists());
        // The one in Recently deleted has the name too.
        db.execute("DELETE FROM entries WHERE uid != 'gone'", []).unwrap();
        assert!(kashy.rename_note("n1", "").unwrap());
        assert!(!kashy.rename_note("n1", "").unwrap());
        kashy.save("n9", "Old", &new("Food", 5)).unwrap();
        assert!(kashy.rename_note("n9", "New").unwrap());
    }

    #[test]
    fn a_payment_that_cannot_be_written_is_an_error() {
        let folder = Folder::new();
        fs::write(folder.0.join("inbox"), "in the way").unwrap();
        assert!(folder.kashy().save("n1", "", &new("Food", 5)).is_err());
    }
}
