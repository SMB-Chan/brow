//! Navigation and origin policy enforced by the Browser process.
//!
//! Actual HTTP/TLS is performed by the embedded engine. This crate only gates
//! which navigations and permission prompts the shell will allow.

use std::collections::HashSet;

use thiserror::Error;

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
pub struct NetworkPolicy {
    allowed_schemes: HashSet<String>,
    blocked_hosts: HashSet<String>,
}

impl Default for NetworkPolicy {
    fn default() -> Self {
        let mut allowed_schemes = HashSet::new();
        allowed_schemes.insert("http".into());
        allowed_schemes.insert("https".into());
        allowed_schemes.insert("about".into());
        allowed_schemes.insert("data".into());
        Self {
            allowed_schemes,
            blocked_hosts: HashSet::new(),
        }
    }
}

impl NetworkPolicy {
    pub fn block_host(&mut self, host: impl Into<String>) {
        self.blocked_hosts.insert(host.into());
    }

    /// Normalize user input into a navigable URL and enforce scheme/host policy.
    pub fn check_navigation(&self, input: &str) -> Result<String, PolicyError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(PolicyError::InvalidUrl);
        }

        let url = if looks_like_url(trimmed) {
            trimmed.to_string()
        } else if looks_like_host(trimmed) {
            format!("https://{trimmed}")
        } else {
            format!(
                "https://duckduckgo.com/?q={}",
                urlencoding_lite(trimmed)
            )
        };

        let scheme = scheme_of(&url).ok_or(PolicyError::InvalidUrl)?;
        if !self.allowed_schemes.contains(scheme) {
            return Err(PolicyError::UnsupportedScheme(scheme.to_string()));
        }

        if let Some(host) = host_of(&url) {
            if self.blocked_hosts.contains(host) {
                return Err(PolicyError::Blocked(host.to_string()));
            }
        }

        Ok(url)
    }
}

fn looks_like_url(s: &str) -> bool {
    s.contains("://") || s.starts_with("about:") || s.starts_with("data:")
}

fn looks_like_host(s: &str) -> bool {
    !s.contains(' ') && (s.contains('.') || s == "localhost")
}

fn scheme_of(url: &str) -> Option<&str> {
    if let Some(idx) = url.find(':') {
        let scheme = &url[..idx];
        if scheme.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.') {
            return Some(scheme);
        }
    }
    None
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.split("://").nth(1)?;
    let hostport = rest
        .split(['/', '?', '#'])
        .next()
        .filter(|s| !s.is_empty())?;
    let host = hostport.split('@').next_back()?;
    let host = if let Some(end) = host.strip_prefix('[') {
        end.split(']').next()?
    } else {
        host.split(':').next().unwrap_or(host)
    };
    if host.is_empty() {
        None
    } else {
        Some(host)
    }
}

fn urlencoding_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                out.push('%');
                out.push(nibble(b >> 4));
                out.push(nibble(b & 0xf));
            }
        }
    }
    out
}

fn nibble(n: u8) -> char {
    char::from(b"0123456789ABCDEF"[n as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_passthrough() {
        let p = NetworkPolicy::default();
        assert_eq!(
            p.check_navigation("https://example.com").unwrap(),
            "https://example.com"
        );
    }

    #[test]
    fn adds_https_for_host() {
        let p = NetworkPolicy::default();
        assert_eq!(
            p.check_navigation("example.com").unwrap(),
            "https://example.com"
        );
    }

    #[test]
    fn blocks_host() {
        let mut p = NetworkPolicy::default();
        p.block_host("evil.test");
        assert!(matches!(
            p.check_navigation("https://evil.test/x"),
            Err(PolicyError::Blocked(_))
        ));
    }

    #[test]
    fn rejects_file_scheme() {
        let p = NetworkPolicy::default();
        assert!(matches!(
            p.check_navigation("file:///etc/passwd"),
            Err(PolicyError::UnsupportedScheme(_))
        ));
    }
}
