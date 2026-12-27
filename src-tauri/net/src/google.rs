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

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum GoogleError {
    /// Called off here or in the browser, or never answered.
    #[error("cancelled")]
    Cancelled,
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
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(failed)?;
        listener.set_nonblocking(true).map_err(failed)?;
        let redirect = format!("http://127.0.0.1:{}", listener.local_addr().map_err(failed)?.port());
        let (state, verifier, nonce) = (random_text(), random_text(), random_text());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let url = Url::parse_with_params(
            &self.auth_url,
            [
                ("client_id", self.id.as_str()),
                ("redirect_uri", &redirect),
                ("response_type", "code"),
                ("scope", "openid email profile"),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("state", &state),
                ("nonce", &nonce),
                ("prompt", "select_account"),
            ],
        )
        .map_err(failed)?;
        open(url.as_str()).map_err(failed)?;

        let code = wait_for_code(&listener, &state, page, cancelled)?;
        self.exchange(&code, &verifier, &redirect, &nonce)
    }

    fn exchange(&self, code: &str, verifier: &str, redirect: &str, nonce: &str) -> Result<SignedIn, GoogleError> {
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", &self.id),
            ("client_secret", &self.secret),
            ("redirect_uri", redirect),
            ("code_verifier", verifier),
        ];
        let (status, text) = read(agent(TOKEN_TIMEOUT).post(&self.token_url).send_form(form)).map_err(failed)?;
        let reply: Value = serde_json::from_str(&text).unwrap_or_default();
        if status != 200 {
            return Err(failed(format!("Google answered {status} {}", reply["error"])));
        }
        let id_token = reply["id_token"].as_str().ok_or_else(|| failed("Google sent no ID token"))?;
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
        let text = |key: &str| claims[key].as_str().map(str::to_owned);
        Ok(SignedIn { id_token: id_token.into(), profile: Profile { name: text("name"), email: text("email") } })
    }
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

    /// Answers one token request the way Google does, and keeps the form it was sent.
    fn token_server(nonce: Arc<Mutex<String>>, audience: &'static str) -> (String, Arc<Mutex<HashMap<String, String>>>) {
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
            let body = serde_json::json!({ "id_token": token }).to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        });
        (url, form)
    }

    /// Signs in with `browse` standing in for the person and their browser. It gets the page Google was asked for.
    fn sign_in(audience: &'static str, browse: impl FnOnce(HashMap<String, String>) + Send + 'static) -> (Result<SignedIn, GoogleError>, HashMap<String, String>) {
        let nonce = Arc::new(Mutex::new(String::new()));
        let (token_url, form) = token_server(nonce.clone(), audience);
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

    #[test]
    fn waiting_can_be_called_off() {
        let result = GoogleClient::new("client", "secret").sign_in(&page(), |_| Ok(()), || true);
        assert_eq!(result, Err(GoogleError::Cancelled));
    }
}
