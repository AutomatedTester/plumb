//! Pass-through host patterns: `example.com`, `*.example.com` (any
//! subdomain, not `example.com` itself), `localhost:7778`, `127.0.0.1:*`
//! (any port) or `[::1]:8080`. A pattern without a port matches only the
//! scheme's default port.

use crate::WorldError;

/// One `pass_through` entry, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPattern {
    /// The entry as written, which events name as `answered_by.host`.
    pub text: String,
}

impl HostPattern {
    /// Parses a `pass_through` entry.
    pub fn parse(text: &str) -> Result<Self, WorldError> {
        Ok(Self {
            text: text.to_owned(),
        })
    }

    /// Whether a request to `url` goes to a host this pattern names.
    pub fn matches(&self, url: &str) -> bool {
        let _ = url;
        false
    }
}

/// The host (lower case, IPv6 in brackets) and port of an absolute URL,
/// with the scheme's default port filled in where it has one.
pub fn host_and_port(url: &str) -> Option<(String, Option<u16>)> {
    let _ = url;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> HostPattern {
        HostPattern::parse(text).unwrap()
    }

    #[test]
    fn urls_give_their_host_and_port() {
        assert_eq!(
            host_and_port("https://App.Test/x?y#z"),
            Some(("app.test".into(), Some(443)))
        );
        assert_eq!(
            host_and_port("http://127.0.0.1:7778/timelines/index.json"),
            Some(("127.0.0.1".into(), Some(7778)))
        );
        assert_eq!(
            host_and_port("ws://user:pw@a.test"),
            Some(("a.test".into(), Some(80)))
        );
        assert_eq!(
            host_and_port("http://[::1]:8080/"),
            Some(("[::1]".into(), Some(8080)))
        );
        assert_eq!(host_and_port("data:text/plain,hi"), None);
        assert_eq!(host_and_port("about:blank"), None);
    }

    #[test]
    fn no_port_means_the_default_port() {
        assert!(p("example.com").matches("https://example.com/a"));
        assert!(p("example.com").matches("http://example.com/a"));
        assert!(p("Example.COM").matches("https://example.com/"));
        assert!(!p("example.com").matches("https://example.com:8443/a"));
        assert!(!p("example.com").matches("https://www.example.com/"));
        assert!(!p("example.com").matches("https://example.com.evil.test/"));
    }

    #[test]
    fn a_port_or_a_star_port() {
        assert!(p("localhost:7778").matches("http://localhost:7778/x"));
        assert!(!p("localhost:7778").matches("http://localhost:7779/x"));
        assert!(p("127.0.0.1:*").matches("http://127.0.0.1:1234/"));
        assert!(p("127.0.0.1:*").matches("http://127.0.0.1/"));
        assert!(p("[::1]:8080").matches("http://[::1]:8080/"));
        assert!(p("localhost:443").matches("https://localhost/"));
    }

    #[test]
    fn a_star_subdomain_needs_a_subdomain() {
        let any = p("*.googleapis.com");
        assert!(any.matches("https://storage.googleapis.com/x"));
        assert!(any.matches("https://a.b.googleapis.com/x"));
        assert!(!any.matches("https://googleapis.com/x"));
        assert!(!any.matches("https://evilgoogleapis.com/x"));
    }

    #[test]
    fn urls_without_a_host_never_pass_through() {
        assert!(!p("localhost:*").matches("data:text/plain,hi"));
        assert!(!p("localhost:*").matches("blob:http://localhost/1"));
    }

    #[test]
    fn entries_that_are_not_host_patterns_are_rejected() {
        for bad in [
            "https://example.com/",
            "example.com/x",
            "",
            "*",
            "a.*.com",
            "example.com:99999",
            "example.com:",
        ] {
            assert_eq!(
                HostPattern::parse(bad),
                Err(WorldError::BadHost(bad.into())),
                "{bad}"
            );
        }
    }
}
