//! One HTTP agent for the whole app: the system's TLS, gzip, a timeout, and bodies read whole.

use std::{sync::OnceLock, time::Duration};

use anyhow::{Context as _, Result};
use serde::de::DeserializeOwned;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

pub fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
        ureq::Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(Duration::from_secs(25)))
            .timeout_connect(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .user_agent("NuvioLite/0.1")
            .build()
            .new_agent()
    })
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>> {
    let mut response = agent().get(url).call().with_context(|| format!("reaching {}", host(url)))?;
    let status = response.status();
    let body = response.body_mut().with_config().limit(64 * 1024 * 1024).read_to_vec()?;
    anyhow::ensure!(status.is_success(), "{} answered {}", host(url), status.as_u16());
    Ok(body)
}

pub fn get_json<T: DeserializeOwned>(url: &str) -> Result<T> {
    let bytes = get_bytes(url)?;
    serde_json::from_slice(&bytes).with_context(|| format!("reading what {} answered", host(url)))
}

pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

/// encodeURIComponent, which is what Stremio addons expect in a path segment.
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
