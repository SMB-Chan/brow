use std::collections::HashSet;

use thiserror::Error;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Initiator {
    Browser,
    Renderer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Block(String),
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PolicyError {
    #[error("unsupported URL scheme: {0}")]
    UnsupportedScheme(String),
    #[error("navigation blocked by policy: {0}")]
    Blocked(String),
    #[error("invalid URL")]
    InvalidUrl,
}

#[derive(Debug, Clone)]
pub struct NavPolicy {
    allowed_schemes: HashSet<String>,
    blocked_hosts: HashSet<String>,
}

impl Default for NavPolicy {
    fn default() -> Self {
        let mut allowed_schemes = HashSet::new();
        allowed_schemes.insert("http".into());
        allowed_schemes.insert("https".into());
        allowed_schemes.insert("about".into());
        // data: only via Initiator::Browser (see check).
        allowed_schemes.insert("data".into());
        Self {
            allowed_schemes,
            blocked_hosts: HashSet::new(),
        }
    }
}

impl NavPolicy {
    pub fn block_host(&mut self, host: impl Into<String>) {
        self.blocked_hosts.insert(normalize_host(&host.into()));
    }
}

pub fn check(url: &Url, initiator: Initiator, policy: &NavPolicy) -> Decision {
    let scheme = url.scheme();
    if scheme == "data" {
        return match initiator {
            Initiator::Browser => Decision::Allow,
            Initiator::Renderer => Decision::Block("data: only browser-initiated".into()),
        };
    }
    if scheme == "file" {
        return Decision::Block("file: scheme denied".into());
    }
    if !policy.allowed_schemes.contains(scheme) {
        return Decision::Block(format!("unsupported scheme: {scheme}"));
    }
    if let Some(host) = url.host_str() {
        let norm = normalize_host(host);
        if policy.blocked_hosts.contains(&norm)
            || policy
                .blocked_hosts
                .iter()
                .any(|b| norm == *b || norm.ends_with(&format!(".{b}")))
        {
            return Decision::Block(norm);
        }
    }
    Decision::Allow
}

fn normalize_host(host: &str) -> String {
    let mut h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    // url crate already IDNA-decodes host_str to unicode/punycode forms; keep lowercase ASCII.
    if h.ends_with('.') {
        h.pop();
    }
    h
}
