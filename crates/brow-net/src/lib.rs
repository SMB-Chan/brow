//! Navigation policy (Browser process). Engine still performs HTTP/TLS.
//!
//! Split: [`omnibox::fixup`] (user input → URL) vs [`policy::check`] (enforce).

pub mod omnibox;
pub mod policy;

pub use omnibox::{fixup, OmniboxError, SearchProvider};
pub use policy::{check, Decision, Initiator, NavPolicy, PolicyError};

use omnibox::OmniboxError as OmniErr;
use policy::NavPolicy as Policy;

/// Backward-compatible facade used by BrowserSession during migration.
#[derive(Debug, Clone, Default)]
pub struct NetworkPolicy {
    inner: Policy,
    search: SearchProvider,
}

impl NetworkPolicy {
    pub fn block_host(&mut self, host: impl Into<String>) {
        self.inner.block_host(host);
    }

    pub fn check_navigation(&self, input: &str) -> Result<String, PolicyError> {
        let url = fixup(input, &self.search).map_err(|e| match e {
            OmniErr::Empty | OmniErr::Invalid => PolicyError::InvalidUrl,
        })?;
        match check(&url, Initiator::Browser, &self.inner) {
            Decision::Allow => Ok(url.into()),
            Decision::Block(reason) => Err(PolicyError::Blocked(reason)),
        }
    }

    pub fn check_url(&self, url: &url::Url, initiator: Initiator) -> Decision {
        check(url, initiator, &self.inner)
    }

    pub fn snapshot(&self) -> Policy {
        self.inner.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_passthrough() {
        let p = NetworkPolicy::default();
        assert_eq!(
            p.check_navigation("https://example.com").unwrap(),
            "https://example.com/"
        );
    }

    #[test]
    fn adds_https_for_host() {
        let p = NetworkPolicy::default();
        assert_eq!(
            p.check_navigation("example.com").unwrap(),
            "https://example.com/"
        );
    }

    #[test]
    fn host_port_not_search() {
        let p = NetworkPolicy::default();
        assert_eq!(
            p.check_navigation("localhost:8080").unwrap(),
            "https://localhost:8080/"
        );
    }

    #[test]
    fn blocks_host_normalized() {
        let mut p = NetworkPolicy::default();
        p.block_host("evil.test");
        assert!(matches!(
            p.check_navigation("https://EVIL.test./x"),
            Err(PolicyError::Blocked(_))
        ));
    }

    #[test]
    fn rejects_file_scheme() {
        let p = NetworkPolicy::default();
        assert!(matches!(
            p.check_navigation("file:///etc/passwd"),
            Err(PolicyError::Blocked(_))
        ));
    }

    #[test]
    fn data_only_browser_initiated() {
        let p = NetworkPolicy::default();
        let data = url::Url::parse("data:text/html,hi").unwrap();
        assert!(matches!(
            p.check_url(&data, Initiator::Browser),
            Decision::Allow
        ));
        assert!(matches!(
            p.check_url(&data, Initiator::Renderer),
            Decision::Block(_)
        ));
    }
}
