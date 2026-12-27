//! Everything Notenest does over the network: its own server, signing in to Google, and Google Drive.

mod drive;
mod google;
mod server;

use std::time::Duration;

use notenest_core::HttpError;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

pub use drive::GoogleDrive;
pub use google::{DriveAccess, GoogleClient, GoogleError, Page, SignedIn};
pub use server::HttpServer;

/// Far more than any backup; this only stops something else from filling the memory.
const MAX_REPLY: u64 = 1 << 30;

/// Windows' own TLS and certificates, so it works behind company proxies the way the browser does.
fn agent(timeout: Duration) -> Agent {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder().tls_config(tls).timeout_global(Some(timeout)).http_status_as_error(false).build().new_agent()
}

fn read_bytes(reply: Result<Response<Body>, ureq::Error>) -> Result<(u16, Vec<u8>), HttpError> {
    let network = |e: ureq::Error| HttpError::Network(e.to_string());
    let mut reply = reply.map_err(network)?;
    let bytes = reply.body_mut().with_config().limit(MAX_REPLY).read_to_vec().map_err(network)?;
    Ok((reply.status().as_u16(), bytes))
}

fn read(reply: Result<Response<Body>, ureq::Error>) -> Result<(u16, String), HttpError> {
    let (status, bytes) = read_bytes(reply)?;
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}
