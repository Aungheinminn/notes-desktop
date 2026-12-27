use std::time::Duration;

use notenest_core::{parse_auth_session, parse_error_code, parse_sync_access, AuthMode, AuthSession, HttpError, Server, SyncAccess};
use serde_json::json;
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::{agent, read};

const ACCOUNT_TIMEOUT: Duration = Duration::from_secs(15);
const SYNC_TIMEOUT: Duration = Duration::from_secs(20);
const JSON: &str = "application/json; charset=utf-8";

pub struct HttpServer {
    base: String,
    account: Agent,
    sync: Agent,
}

impl HttpServer {
    pub fn new(base: &str) -> HttpServer {
        HttpServer { base: base.trim_end_matches('/').into(), account: agent(ACCOUNT_TIMEOUT), sync: agent(SYNC_TIMEOUT) }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }
}

fn checked(reply: Result<Response<Body>, ureq::Error>) -> Result<String, HttpError> {
    let (status, text) = read(reply)?;
    if (200..300).contains(&status) {
        return Ok(text);
    }
    Err(HttpError::Status { status, code: parse_error_code(&text) })
}

impl Server for HttpServer {
    fn authenticate(&self, id_token: &str, mode: AuthMode) -> Result<AuthSession, HttpError> {
        let body = json!({ "idToken": id_token, "mode": mode.name() }).to_string();
        parse_auth_session(&checked(self.account.post(self.url("/api/auth/google")).header("Content-Type", JSON).send(body))?)
    }

    fn me(&self, token: &str) -> Result<SyncAccess, HttpError> {
        parse_sync_access(&checked(self.account.get(self.url("/api/me")).header("Authorization", format!("Bearer {token}")).call())?)
    }

    fn delete_me(&self, token: &str) -> Result<(), HttpError> {
        checked(self.account.delete(self.url("/api/me")).header("Authorization", format!("Bearer {token}")).call()).map(drop)
    }

    fn sync(&self, token: &str, body: &str) -> Result<String, HttpError> {
        checked(self.sync.post(self.url("/api/sync")).header("Authorization", format!("Bearer {token}")).header("Content-Type", JSON).send(body))
    }
}
