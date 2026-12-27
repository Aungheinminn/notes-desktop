//! Everything Notenest does over the network: its own server, and signing in to Google.

mod google;
mod server;

use std::time::Duration;

use notenest_core::HttpError;
use ureq::http::Response;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::{Agent, Body};

pub use google::{GoogleClient, GoogleError, Page, SignedIn};
pub use server::HttpServer;

/// The server answers with at most about 2 MB; this only stops something else from filling the memory.
const MAX_REPLY: u64 = 64 << 20;

/// Windows' own TLS and certificates, so it works behind company proxies the way the browser does.
fn agent(timeout: Duration) -> Agent {
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder().tls_config(tls).timeout_global(Some(timeout)).http_status_as_error(false).build().new_agent()
}

fn read(reply: Result<Response<Body>, ureq::Error>) -> Result<(u16, String), HttpError> {
    let network = |e: ureq::Error| HttpError::Network(e.to_string());
    let mut reply = reply.map_err(network)?;
    let text = reply.body_mut().with_config().limit(MAX_REPLY).read_to_string().map_err(network)?;
    Ok((reply.status().as_u16(), text))
}
