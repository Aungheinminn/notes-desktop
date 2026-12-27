//! The Google Drive v3 REST API, with an access token for the app's hidden folder (`drive.appdata`, by name) and the
//! files it made in My Drive (`drive.file`, by id).

use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use notenest_core::{Drive, HttpError};
use rand::Rng;
use serde_json::{json, Value};
use ureq::Agent;
use url::Url;

use crate::{agent, read_bytes};

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
const FOLDER: &str = "application/vnd.google-apps.folder";
const JSON: &str = "application/json; charset=UTF-8";
/// For a whole request, so a big backup still fits through a slow connection.
const TIMEOUT: Duration = Duration::from_secs(5 * 60);

type Http<T> = Result<T, HttpError>;

pub struct GoogleDrive {
    token: String,
    agent: Agent,
    api: String,
    upload: String,
}

fn unexpected() -> HttpError {
    HttpError::Format("Google Drive answered something else".into())
}

/// An item that is already gone needs no deleting.
fn unless_gone(result: Http<Vec<u8>>) -> Http<()> {
    match result {
        Ok(_) | Err(HttpError::Status { status: 404, .. }) => Ok(()),
        Err(e) => Err(e),
    }
}

impl GoogleDrive {
    pub fn new(token: &str) -> GoogleDrive {
        GoogleDrive { token: token.into(), agent: agent(TIMEOUT), api: API.into(), upload: UPLOAD.into() }
    }

    /// Stands in for Google in tests.
    pub fn with_urls(self, api: String, upload: String) -> GoogleDrive {
        GoogleDrive { api, upload, ..self }
    }

    fn call(&self, method: &str, url: &str, body: Option<(&[u8], &str)>) -> Http<Vec<u8>> {
        let bearer = format!("Bearer {}", self.token);
        let reply = match (method, body) {
            ("GET", _) => self.agent.get(url).header("Authorization", bearer).call(),
            ("DELETE", _) => self.agent.delete(url).header("Authorization", bearer).call(),
            ("PATCH", Some((bytes, mime))) => self.agent.patch(url).header("Authorization", bearer).header("Content-Type", mime).send(bytes),
            (_, body) => {
                let (bytes, mime) = body.unwrap_or((b"", JSON));
                self.agent.post(url).header("Authorization", bearer).header("Content-Type", mime).send(bytes)
            }
        };
        let (status, bytes) = read_bytes(reply)?;
        if (200..300).contains(&status) { Ok(bytes) } else { Err(HttpError::Status { status, code: None }) }
    }

    /// Every file of that name in the hidden folder, newest first.
    fn find_all(&self, name: &str) -> Http<Vec<String>> {
        let q = format!("name = '{}' and trashed = false", name.replace('\'', "\\'"));
        let url = Url::parse_with_params(
            &format!("{}/files", self.api),
            [("spaces", "appDataFolder"), ("q", &q), ("fields", "files(id)"), ("orderBy", "modifiedTime desc"), ("pageSize", "100")],
        )
        .map_err(|_| unexpected())?;
        let reply: Value = serde_json::from_slice(&self.call("GET", url.as_str(), None)?).map_err(|_| unexpected())?;
        let files = reply["files"].as_array().ok_or_else(unexpected)?;
        Ok(files.iter().filter_map(|f| f["id"].as_str().map(str::to_owned)).collect())
    }

    /// Metadata and content in one request. Returns the new file's id.
    fn create(&self, metadata: &Value, bytes: &[u8], mime: &str) -> Http<String> {
        let mut random = [0u8; 18];
        rand::rng().fill_bytes(&mut random);
        let boundary = format!("notes-{}", URL_SAFE_NO_PAD.encode(random));
        let head = format!("--{boundary}\r\nContent-Type: {JSON}\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Type: {mime}\r\n\r\n");
        let body = [head.as_bytes(), bytes, format!("\r\n--{boundary}--\r\n").as_bytes()].concat();
        id_of(&self.call("POST", &format!("{}/files?uploadType=multipart&fields=id", self.upload), Some((&body, &format!("multipart/related; boundary={boundary}"))))?)
    }

    fn create_hidden(&self, name: &str, bytes: &[u8], mime: &str) -> Http<String> {
        self.create(&json!({ "name": name, "parents": ["appDataFolder"] }), bytes, mime)
    }
}

fn id_of(reply: &[u8]) -> Http<String> {
    let reply: Value = serde_json::from_slice(reply).map_err(|_| unexpected())?;
    reply["id"].as_str().map(str::to_owned).ok_or_else(unexpected)
}

impl Drive for GoogleDrive {
    fn read(&self, name: &str) -> Http<Option<Vec<u8>>> {
        match self.find_all(name)?.first() {
            Some(id) => self.call("GET", &format!("{}/files/{id}?alt=media", self.api), None).map(Some),
            None => Ok(None),
        }
    }

    fn write(&self, name: &str, bytes: &[u8], mime: &str) -> Http<()> {
        match self.find_all(name)?.first() {
            Some(id) => self.update_file(id, bytes, mime),
            None => self.create_hidden(name, bytes, mime).map(drop),
        }
    }

    fn replace(&self, name: &str, bytes: &[u8], mime: &str) -> Http<()> {
        let older = self.find_all(name)?;
        self.create_hidden(name, bytes, mime)?;
        older.iter().try_for_each(|id| self.delete(id))
    }

    fn delete_named(&self, name: &str) -> Http<()> {
        self.find_all(name)?.iter().try_for_each(|id| self.delete(id))
    }

    fn delete_older(&self, name: &str) -> Http<()> {
        self.find_all(name)?.iter().skip(1).try_for_each(|id| self.delete(id))
    }

    fn is_live(&self, id: &str) -> Http<bool> {
        match self.call("GET", &format!("{}/files/{id}?fields=trashed", self.api), None) {
            Ok(reply) => Ok(serde_json::from_slice::<Value>(&reply).map_err(|_| unexpected())?["trashed"].as_bool() != Some(true)),
            Err(HttpError::Status { status: 404, .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn create_folder(&self, name: &str, parent: Option<&str>) -> Http<String> {
        let metadata = json!({ "name": name, "mimeType": FOLDER, "parents": [parent.unwrap_or("root")] }).to_string();
        id_of(&self.call("POST", &format!("{}/files?fields=id", self.api), Some((metadata.as_bytes(), JSON)))?)
    }

    fn create_file(&self, name: &str, parent: &str, bytes: &[u8], mime: &str) -> Http<String> {
        let kind = mime.split(';').next().unwrap_or(mime);
        self.create(&json!({ "name": name, "mimeType": kind, "parents": [parent] }), bytes, mime)
    }

    fn update_file(&self, id: &str, bytes: &[u8], mime: &str) -> Http<()> {
        self.call("PATCH", &format!("{}/files/{id}?uploadType=media", self.upload), Some((bytes, mime))).map(drop)
    }

    fn update_metadata(&self, id: &str, name: Option<&str>, moved: Option<(&str, &str)>) -> Http<()> {
        let mut metadata = json!({ "trashed": false });
        if let Some(name) = name {
            metadata["name"] = name.into();
        }
        let parents = moved.map(|(from, to)| format!("&addParents={to}&removeParents={from}")).unwrap_or_default();
        self.call("PATCH", &format!("{}/files/{id}?fields=id{parents}", self.api), Some((metadata.to_string().as_bytes(), JSON))).map(drop)
    }

    fn trash(&self, id: &str) -> Http<()> {
        unless_gone(self.call("PATCH", &format!("{}/files/{id}?fields=id", self.api), Some((br#"{"trashed":true}"#, JSON))))
    }

    fn delete(&self, id: &str) -> Http<()> {
        unless_gone(self.call("DELETE", &format!("{}/files/{id}", self.api), None))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Debug)]
    struct Request {
        method: String,
        path: String,
        head: String,
        body: Vec<u8>,
    }

    /// Google Drive's files API for the hidden folder, on a real port so the whole client is tried.
    #[derive(Default)]
    struct FakeGoogle {
        files: Mutex<BTreeMap<String, (String, Vec<u8>)>>,
        requests: Mutex<Vec<Request>>,
        status: Mutex<Option<u16>>,
    }

    impl FakeGoogle {
        fn answer(&self, r: &Request) -> (u16, Vec<u8>) {
            if let Some(status) = *self.status.lock().unwrap() {
                return (status, vec![]);
            }
            let url = Url::parse("http://x").unwrap().join(&r.path).unwrap();
            let query: BTreeMap<String, String> = url.query_pairs().into_owned().collect();
            let id = url.path().split("/files").last().unwrap().trim_start_matches('/').to_owned();
            let mut files = self.files.lock().unwrap();
            match (r.method.as_str(), id.is_empty()) {
                ("GET", true) => {
                    assert_eq!(query["spaces"], "appDataFolder");
                    let name = query["q"].split('\'').nth(1).unwrap();
                    // Newest first, as asked for.
                    let ids: Vec<Value> = files.iter().rev().filter(|(_, f)| f.0 == name).map(|(id, _)| json!({ "id": id })).collect();
                    (200, json!({ "files": ids }).to_string().into_bytes())
                }
                ("GET", false) if query.contains_key("alt") => (200, files[&id].1.clone()),
                ("GET", false) => if files.contains_key(&id) { (200, br#"{"trashed":false}"#.to_vec()) } else { (404, vec![]) },
                ("POST", _) => {
                    let split = |needle: &[u8], hay: &[u8]| hay.windows(needle.len()).position(|w| w == needle).unwrap();
                    let new = format!("f{:03}", files.len() + 1);
                    if !r.head.contains("multipart/related") {
                        return (200, br#"{"id":"folder"}"#.to_vec());
                    }
                    let first = &r.body[split(b"\r\n\r\n", &r.body) + 4..];
                    let end = split(b"\r\n--", first);
                    let name = serde_json::from_slice::<Value>(&first[..end]).unwrap()["name"].as_str().unwrap().to_owned();
                    let second = &first[end + 4..];
                    let content = &second[split(b"\r\n\r\n", second) + 4..];
                    let content = &content[..content.windows(4).rposition(|w| w == b"\r\n--").unwrap()];
                    files.insert(new.clone(), (name, content.to_vec()));
                    (200, json!({ "id": new }).to_string().into_bytes())
                }
                ("PATCH", _) if r.path.contains("/upload/") => {
                    files.get_mut(&id).unwrap().1 = r.body.clone();
                    (200, b"{}".to_vec())
                }
                ("PATCH", _) => (200, b"{}".to_vec()),
                ("DELETE", _) => if files.remove(&id).is_some() { (204, vec![]) } else { (404, vec![]) },
                _ => (400, vec![]),
            }
        }
    }

    fn start() -> (GoogleDrive, Arc<FakeGoogle>) {
        let google = Arc::new(FakeGoogle::default());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let served = google.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut data = Vec::new();
                let mut buffer = [0u8; 65536];
                let head_end = loop {
                    let n = stream.read(&mut buffer).unwrap();
                    data.extend_from_slice(&buffer[..n]);
                    if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at;
                    }
                };
                let head = String::from_utf8(data[..head_end].to_vec()).unwrap();
                let length = head.to_lowercase().split("content-length: ").nth(1).map_or(0, |v| v.lines().next().unwrap().parse::<usize>().unwrap());
                while data.len() < head_end + 4 + length {
                    let n = stream.read(&mut buffer).unwrap();
                    data.extend_from_slice(&buffer[..n]);
                }
                let mut first = head.lines().next().unwrap().split(' ');
                let request = Request { method: first.next().unwrap().into(), path: first.next().unwrap().into(), head: head.clone(), body: data[head_end + 4..].to_vec() };
                let (status, body) = served.answer(&request);
                served.requests.lock().unwrap().push(request);
                write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                stream.write_all(&body).unwrap();
            }
        });
        (GoogleDrive::new("token-1").with_urls(format!("{base}/drive/v3"), format!("{base}/upload/drive/v3")), google)
    }

    #[test]
    fn files_are_created_in_the_hidden_folder_and_read_back() {
        let (drive, google) = start();
        let bytes = [0, 1, 2, 255, 10, 13, 13, 10, 45, 45];
        assert_eq!(drive.read("backup").unwrap(), None);
        drive.write("backup", &bytes, "application/gzip").unwrap();
        assert_eq!(drive.read("backup").unwrap().unwrap(), bytes);
        let requests = google.requests.lock().unwrap();
        let create = requests.iter().find(|r| r.method == "POST").unwrap();
        assert!(create.path.starts_with("/upload/drive/v3/files?uploadType=multipart"));
        assert!(String::from_utf8_lossy(&create.body).contains(r#""parents":["appDataFolder"]"#));
        assert!(requests.iter().all(|r| r.head.to_lowercase().contains("authorization: bearer token-1")));
    }

    #[test]
    fn writing_again_replaces_the_content() {
        let (drive, google) = start();
        drive.write("key", b"one", JSON).unwrap();
        drive.write("key", b"two", JSON).unwrap();
        assert_eq!(drive.read("key").unwrap().unwrap(), b"two");
        assert_eq!(google.files.lock().unwrap().len(), 1);
    }

    #[test]
    fn replacing_uploads_before_it_deletes() {
        let (drive, google) = start();
        drive.write("backup", b"older", "application/gzip").unwrap();
        google.requests.lock().unwrap().clear();
        drive.replace("backup", b"newer", "application/gzip").unwrap();
        assert_eq!(drive.read("backup").unwrap().unwrap(), b"newer");
        assert_eq!(google.files.lock().unwrap().len(), 1);
        let methods: Vec<_> = google.requests.lock().unwrap().iter().map(|r| r.method.clone()).collect();
        assert!(methods.iter().position(|m| m == "POST") < methods.iter().position(|m| m == "DELETE"));
        drive.delete_named("backup").unwrap();
        assert_eq!(drive.read("backup").unwrap(), None);
    }

    #[test]
    fn my_drive_items_are_made_moved_and_trashed_by_id() {
        let (drive, google) = start();
        assert_eq!(drive.create_folder("Notes", None).unwrap(), "folder");
        drive.create_file("Plan.txt", "x", b"hi", "text/plain; charset=UTF-8").unwrap();
        drive.update_metadata("f", Some("New.txt"), Some(("a", "b"))).unwrap();
        drive.trash("f").unwrap();
        drive.delete("gone").unwrap();
        assert!(!drive.is_live("gone").unwrap() && drive.is_live("f001").unwrap());
        let requests = google.requests.lock().unwrap();
        let body = |i: usize| String::from_utf8_lossy(&requests[i].body).into_owned();
        assert!(body(0).contains(FOLDER) && body(0).contains(r#""parents":["root"]"#));
        assert!(body(1).contains("Content-Type: text/plain; charset=UTF-8\r\n\r\nhi") && body(1).contains(r#""mimeType":"text/plain""#));
        assert!(requests[2].path.ends_with("/files/f?fields=id&addParents=b&removeParents=a") && body(2).contains(r#""trashed":false"#));
        assert_eq!(body(3), r#"{"trashed":true}"#);
    }

    #[test]
    fn access_taken_back_is_reported() {
        let (drive, google) = start();
        *google.status.lock().unwrap() = Some(401);
        assert_eq!(drive.read("backup"), Err(HttpError::Status { status: 401, code: None }));
    }
}
