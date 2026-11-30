use thiserror::Error;
use url::Url;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum OmniboxError {
    #[error("empty input")]
    Empty,
    #[error("invalid url")]
    Invalid,
}

#[derive(Debug, Clone)]
pub struct SearchProvider {
    /// `{query}` placeholder is URL-encoded and substituted.
    pub template: String,
}

impl Default for SearchProvider {
    fn default() -> Self {
        Self {
            template: "https://duckduckgo.com/?q={query}".into(),
        }
    }
}

/// Turn omnibox text into a URL (no policy enforcement).
pub fn fixup(input: &str, search: &SearchProvider) -> Result<Url, OmniboxError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(OmniboxError::Empty);
    }

    // Prefer host:port / localhost before Url::parse — "localhost:8080" would
    // otherwise be accepted as scheme "localhost".
    if looks_like_host(trimmed) {
        let candidate = format!("https://{trimmed}");
        return Url::parse(&candidate).map_err(|_| OmniboxError::Invalid);
    }

    if looks_like_absolute_url(trimmed) {
        return Url::parse(trimmed).map_err(|_| OmniboxError::Invalid);
    }

    let encoded = urlencoding_lite(trimmed);
    let built = search.template.replace("{query}", &encoded);
    Url::parse(&built).map_err(|_| OmniboxError::Invalid)
}

fn looks_like_absolute_url(s: &str) -> bool {
    s.contains("://") || s.starts_with("about:") || s.starts_with("data:")
}

fn looks_like_host(s: &str) -> bool {
    if s.contains(' ') || looks_like_absolute_url(s) {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower == "localhost" || lower.starts_with("localhost:") {
        return true;
    }
    // host or host:port with a dot
    if s.contains('.') {
        return true;
    }
    false
}

fn urlencoding_lite(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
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
