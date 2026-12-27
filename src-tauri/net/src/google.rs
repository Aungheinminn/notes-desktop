//! Google sign-in for desktop apps: the browser asks the person, and Google sends the answer to a port this PC
//! listens on. PKCE and `state` tie that answer to the question asked here.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use notenest_core::Profile;
use rand::Rng;
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{agent, read};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Someone who closed the browser tab never answers, so waiting has to end by itself.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
const POLL: Duration = Duration::from_millis(100);
const TOKEN_TIMEOUT: Duration = Duration::from_secs(15);

const SIGN_IN_SCOPES: &str = "openid email profile";
/// The app's hidden folder, and only the files the app made itself in My Drive.
const DRIVE_SCOPES: [&str; 2] = ["https://www.googleapis.com/auth/drive.appdata", "https://www.googleapis.com/auth/drive.file"];

pub struct GoogleClient {
    pub id: String,
    /// Google gives desktop apps one and requires it, but doesn't treat it as secret: anyone can read it in the app.
    pub secret: String,
    auth_url: String,
    token_url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignedIn {
    pub id_token: String,
    pub profile: Profile,
}

/// Permission for Drive, from the person in the browser or renewed without them.
#[derive(Debug, Clone, PartialEq)]
pub struct DriveAccess {
    pub access_token: String,
    /// Asks Google for the next access token. None when the last one still stands.
    pub refresh_token: Option<String>,
    /// The account that agreed, when it was asked.
    pub email: Option<String>,
    pub lasts: Duration,
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum GoogleError {
    /// Called off here or in the browser, or never answered.
    #[error("cancelled")]
    Cancelled,
    /// Google wants the person to agree again, or they didn't agree to everything Drive backup needs.
    #[error("needs permission")]
    NeedsPerson,
    #[error("couldn't reach Google")]
    Offline,
    #[error("{0}")]
    Failed(String),
}

/// What the browser tab says once it is done.
pub struct Page {
    pub title: String,
    pub done: String,
    pub cancelled: String,
}

fn random_text() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn failed(e: impl ToString) -> GoogleError {
    GoogleError::Failed(e.to_string())
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn answer(mut stream: &TcpStream, status: &str, page: &Page, message: &str) {
    let body = format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{title}</title><style>body{{font:18px/1.5 'Segoe UI',sans-serif;display:grid;place-content:center;height:90vh;text-align:center;color-scheme:light dark}}</style><h1>{title}</h1><p>{message}</p>",
        title = escape(&page.title),
        message = escape(message),
    );
    let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
}

/// The address a browser asked for, from the first line of its request.
fn requested(stream: &mut TcpStream) -> Option<Url> {
    // Browsers open spare connections and leave them silent.
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut buffer = [0u8; 8192];
    let mut used = 0;
    while !buffer[..used].contains(&b'\n') {
        match stream.read(&mut buffer[used..]) {
            Ok(0) | Err(_) => return None,
            Ok(n) => used += n,
        }
    }
    let line = std::str::from_utf8(&buffer[..used]).ok()?.lines().next()?;
    let path = line.strip_prefix("GET ")?.split(' ').next()?;
    Url::parse("http://127.0.0.1").ok()?.join(path).ok()
}

impl GoogleClient {
    pub fn new(id: &str, secret: &str) -> GoogleClient {
        GoogleClient { id: id.into(), secret: secret.into(), auth_url: AUTH_URL.into(), token_url: TOKEN_URL.into() }
    }

    /// Stands in for Google in tests.
    pub fn with_urls(self, auth_url: String, token_url: String) -> GoogleClient {
        GoogleClient { auth_url, token_url, ..self }
    }

    /// Opens the browser with `open` and waits for the person to finish there. `cancelled` is asked now and then.
    pub fn sign_in(&self, page: &Page, open: impl FnOnce(&str) -> Result<(), String>, cancelled: impl Fn() -> bool) -> Result<SignedIn, GoogleError> {
        let (reply, id_token, claims) = self.ask(SIGN_IN_SCOPES, &[("prompt", "select_account")], page, open, cancelled)?;
        drop(reply);
        let text = |key: &str| claims[key].as_str().map(str::to_owned);
        Ok(SignedIn { id_token, profile: Profile { name: text("name"), email: text("email") } })
    }

    /// Asks the person to let the app use its own part of their Drive. `email` is the account to offer first.
    pub fn ask_for_drive(&self, email: &str, page: &Page, open: impl FnOnce(&str) -> Result<(), String>, cancelled: impl Fn() -> bool) -> Result<DriveAccess, GoogleError> {
        let scopes = format!("openid email {}", DRIVE_SCOPES.join(" "));
        // Google only gives a refresh token when it asks for consent.
        let (reply, _, claims) = self.ask(&scopes, &[("access_type", "offline"), ("prompt", "consent"), ("login_hint", email)], page, open, cancelled)?;
        // The person can untick either of them on Google's page.
        let granted: Vec<&str> = reply["scope"].as_str().unwrap_or_default().split(' ').collect();
        if !DRIVE_SCOPES.iter().all(|scope| granted.contains(scope)) {
            return Err(GoogleError::NeedsPerson);
        }
        let access = access_of(&reply)?;
        if access.refresh_token.is_none() {
            return Err(failed("Google sent no refresh token"));
        }
        Ok(DriveAccess { email: claims["email"].as_str().map(str::to_owned), ..access })
    }

    /// A new access token, without the person.
    pub fn renew_drive(&self, refresh_token: &str) -> Result<DriveAccess, GoogleError> {
        let form = [("grant_type", "refresh_token"), ("refresh_token", refresh_token), ("client_id", &self.id), ("client_secret", &self.secret)];
        let (status, reply) = self.token(form)?;
        match status {
            200 => access_of(&reply),
            // Taken back in the Google account, or too old.
            _ if reply["error"] == "invalid_grant" => Err(GoogleError::NeedsPerson),
            _ => Err(failed(format!("Google answered {status} {}", reply["error"]))),
        }
    }

    /// Returns Google's reply, the ID token in it, and what that token says.
    fn ask(&self, scopes: &str, extra: &[(&str, &str)], page: &Page, open: impl FnOnce(&str) -> Result<(), String>, cancelled: impl Fn() -> bool) -> Result<(Value, String, Value), GoogleError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(failed)?.port());
        let (state, verifier, nonce) = (random_text(), random_text(), random_text());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = Url::parse_with_params(
            &self.auth_url,
            [
                ("client_id", self.id.as_str()),
                ("redirect_uri", &redirect),
                ("response_type", "code"),
                ("scope", scopes),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("nonce", &nonce),
            ],
        )
        .map_err(failed)?;
        url.query_pairs_mut().extend_pairs(extra);
        open(url.as_str()).map_err(failed)?;

        let code = wait_for_code(&listener, &state, page, cancelled)?;
        self.exchange(&code, &verifier, &redirect, &nonce)
    }

    fn exchange(&self, code: &str, verifier: &str, redirect: &str, nonce: &str) -> Result<(Value, String, Value), GoogleError> {
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &self.id),
            ("client_secret", &self.secret),
            ("redirect_uri", redirect),
            ("code_verifier", verifier),
        ];
        let (status, reply) = self.token(form)?;
        if status != 200 {
            return Err(failed(format!("Google answered {status} {}", reply["error"])));
        }
        let id_token = reply["id_token"].as_str().ok_or_else(|| failed("Google sent no ID token"))?.to_owned();
        // It came straight from Google over TLS, so its signature needs no check here; the server does check it.
        let claims: Value = id_token
            .split('.')
            .nth(1)
            .and_then(|part| URL_SAFE_NO_PAD.decode(part).ok())
            .and_then(|json| serde_json::from_slice(&json).ok())
            .ok_or_else(|| failed("Google's ID token can't be read"))?;
        if claims["nonce"].as_str() != Some(nonce) || claims["aud"].as_str() != Some(&self.id) {
            return Err(failed("Google's ID token is for another sign-in"));
        }
        Ok((reply, id_token, claims))
    }

    fn token<const N: usize>(&self, form: [(&str, &str); N]) -> Result<(u16, Value), GoogleError> {
        let (status, text) = read(agent(TOKEN_TIMEOUT).post(&self.token_url).send_form(form)).map_err(|_| GoogleError::Offline)?;
        if status >= 500 {
            return Err(GoogleError::Offline);
        }
        Ok((status, serde_json::from_str(&text).unwrap_or_default()))
    }
}

fn access_of(reply: &Value) -> Result<DriveAccess, GoogleError> {
    Ok(DriveAccess {
        access_token: reply["access_token"].as_str().ok_or_else(|| failed("Google sent no access token"))?.into(),
        refresh_token: reply["refresh_token"].as_str().map(str::to_owned),
        email: None,
        lasts: Duration::from_secs(reply["expires_in"].as_u64().unwrap_or(0)),
    })
}

fn wait_for_code(listener: &TcpListener, state: &str, page: &Page, cancelled: impl Fn() -> bool) -> Result<String, GoogleError> {
    let started = Instant::now();
    loop {
        if cancelled() || started.elapsed() > PATIENCE {
            return Err(GoogleError::Cancelled);
        }
        let mut stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(POLL);
                continue;
            }
            Err(e) => return Err(failed(e)),
        };
        let Some(url) = requested(&mut stream) else { continue };
        let value = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
        // Anything else on this PC can knock here too; only the answer to this very question counts.
        if value("state").as_deref() != Some(state) {
            answer(&stream, "404 Not Found", page, "");
            continue;
        }
        let Some(code) = value("code") else {
            answer(&stream, "200 OK", page, &page.cancelled);
            return match value("error").as_deref() {
                Some("access_denied") | None => Err(GoogleError::Cancelled),
                Some(error) => Err(failed(error)),
            };
        };
        answer(&stream, "200 OK", page, &page.done);
        return Ok(code);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use super::*;

    fn page() -> Page {
        Page { title: "Notenest".into(), done: "You <can> close this tab".into(), cancelled: "Not signed in".into() }
    }

    fn get(url: &str) -> (u16, String) {
        read(agent(TOKEN_TIMEOUT).get(url).call()).unwrap()
    }

    /// Answers one token request the way Google does, and keeps the form it was sent. `scope` is what was agreed to.
    fn token_server(nonce: Arc<Mutex<String>>, audience: &'static str, scope: &'static str) -> (String, Arc<Mutex<HashMap<String, String>>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}/token", listener.local_addr().unwrap().port());
        let form = Arc::new(Mutex::new(HashMap::new()));
        let kept = form.clone();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut text = String::new();
            let mut buffer = [0u8; 4096];
            loop {
                let n = stream.read(&mut buffer).unwrap();
                text.push_str(std::str::from_utf8(&buffer[..n]).unwrap());
                let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                let length: usize = head.to_lowercase().split("content-length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
                if body.len() >= length {
                    *kept.lock().unwrap() = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
                    break;
                }
            }
            let claims = serde_json::json!({ "aud": audience, "nonce": *nonce.lock().unwrap(), "name": "Mia Tan", "email": "mia@example.com" });
            let token = format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims.to_string()));
            let body = serde_json::json!({ "id_token": token, "access_token": "access", "refresh_token": "refresh", "expires_in": 3599, "scope": scope }).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        (url, form)
    }

    /// Signs in with `browse` standing in for the person and their browser. It gets the page Google was asked for.
    fn sign_in(audience: &'static str, browse: impl FnOnce(HashMap<String, String>) + Send + 'static) -> (Result<SignedIn, GoogleError>, HashMap<String, String>) {
        let nonce = Arc::new(Mutex::new(String::new()));
        let (token_url, form) = token_server(nonce.clone(), audience, "");
        let client = GoogleClient::new("client", "secret").with_urls("http://google.test/auth".into(), token_url);
        let open = move |url: &str| {
            let asked: HashMap<String, String> = Url::parse(url).unwrap().query_pairs().into_owned().collect();
            *nonce.lock().unwrap() = asked["nonce"].clone();
            std::thread::spawn(move || browse(asked));
            Ok(())
        };
        let result = client.sign_in(&page(), open, || false);
        let form = form.lock().unwrap().clone();
        (result, form)
    }

    #[test]
    fn signs_in_through_the_browser() {
        let (result, form) = sign_in("client", |asked| {
            assert_eq!(asked["scope"], "openid email profile");
            let (status, _) = get(&format!("{}/favicon.ico", asked["redirect_uri"]));
            assert_eq!(status, 404);
            let (status, text) = get(&format!("{}/?state={}&code=4%2Fabc", asked["redirect_uri"], asked["state"]));
            assert!(status == 200 && text.contains("You &lt;can&gt; close this tab"));
        });
        assert_eq!(result.unwrap().profile, Profile { name: Some("Mia Tan".into()), email: Some("mia@example.com".into()) });
        assert_eq!((form["code"].as_str(), form["client_secret"].as_str()), ("4/abc", "secret"));
        assert!(form["redirect_uri"].starts_with("http://127.0.0.1:") && form["code_verifier"].len() >= 43);
    }

    #[test]
    fn an_answer_with_the_wrong_state_is_ignored() {
        let (result, form) = sign_in("client", |asked| {
            assert_eq!(get(&format!("{}/?state=guess&code=evil", asked["redirect_uri"])).0, 404);
            get(&format!("{}/?state={}&code=good", asked["redirect_uri"], asked["state"]));
        });
        assert!(result.is_ok());
        assert_eq!(form["code"], "good");
    }

    #[test]
    fn saying_no_in_the_browser_calls_it_off() {
        let (result, _) = sign_in("client", |asked| {
            get(&format!("{}/?state={}&error=access_denied", asked["redirect_uri"], asked["state"]));
        });
        assert_eq!(result, Err(GoogleError::Cancelled));
    }

    #[test]
    fn a_token_for_another_app_is_refused() {
        let (result, _) = sign_in("someone else", |asked| {
            get(&format!("{}/?state={}&code=x", asked["redirect_uri"], asked["state"]));
        });
        assert!(matches!(result, Err(GoogleError::Failed(_))));
    }

    fn ask_for_drive(scope: &'static str) -> Result<DriveAccess, GoogleError> {
        let nonce = Arc::new(Mutex::new(String::new()));
        let (token_url, _) = token_server(nonce.clone(), "client", scope);
        let client = GoogleClient::new("client", "secret").with_urls("http://google.test/auth".into(), token_url);
        let open = move |url: &str| {
            let asked: HashMap<String, String> = Url::parse(url).unwrap().query_pairs().into_owned().collect();
            assert_eq!((asked["access_type"].as_str(), asked["prompt"].as_str(), asked["login_hint"].as_str()), ("offline", "consent", "mia@example.com"));
            *nonce.lock().unwrap() = asked["nonce"].clone();
            std::thread::spawn(move || get(&format!("{}/?state={}&code=x", asked["redirect_uri"], asked["state"])));
            Ok(())
        };
        client.ask_for_drive("mia@example.com", &page(), open, || false)
    }

    #[test]
    fn drive_needs_both_permissions() {
        let both = "openid https://www.googleapis.com/auth/drive.file https://www.googleapis.com/auth/drive.appdata";
        let access = ask_for_drive(both).unwrap();
        assert_eq!((access.access_token.as_str(), access.refresh_token.as_deref(), access.email.as_deref()), ("access", Some("refresh"), Some("mia@example.com")));
        assert_eq!(access.lasts, Duration::from_secs(3599));
        assert_eq!(ask_for_drive("openid https://www.googleapis.com/auth/drive.file"), Err(GoogleError::NeedsPerson));
    }

    #[test]
    fn renewing_tells_a_refusal_from_being_offline() {
        let (token_url, form) = token_server(Default::default(), "client", "");
        let client = GoogleClient::new("client", "secret").with_urls(String::new(), token_url);
        assert_eq!(client.renew_drive("refresh").unwrap().access_token, "access");
        let sent = form.lock().unwrap().clone();
        assert_eq!((sent["grant_type"].as_str(), sent["refresh_token"].as_str()), ("refresh_token", "refresh"));

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}/token", listener.local_addr().unwrap().port());
        let refusal = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]).unwrap();
            let body = r#"{"error":"invalid_grant"}"#;
            write!(stream, "HTTP/1.1 400 Bad\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        let client = client.with_urls(String::new(), url);
        assert_eq!(client.renew_drive("refresh"), Err(GoogleError::NeedsPerson));
        refusal.join().unwrap();
        assert_eq!(client.renew_drive("refresh"), Err(GoogleError::Offline));
    }

    #[test]
    fn waiting_can_be_called_off() {
        let result = GoogleClient::new("client", "secret").sign_in(&page(), |_| Ok(()), || true);
        assert_eq!(result, Err(GoogleError::Cancelled));
    }
}
