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
    /// The host in lower case, without the `*.` of a subdomain pattern.
    host: String,
    /// True for `*.host`: any subdomain of `host`, not `host` itself.
    subdomains: bool,
    port: Port,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Port {
    Default,
    Any,
    Is(u16),
}

impl HostPattern {
    /// Parses a `pass_through` entry.
    pub fn parse(text: &str) -> Result<Self, WorldError> {
        let bad = || WorldError::BadHost(text.to_owned());
        let (subdomains, rest) = match text.strip_prefix("*.") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        // An IPv6 host is bracketed; otherwise the port follows the last colon.
        let (host, port) = if rest.starts_with('[') {
            let end = rest.find(']').ok_or_else(bad)?;
            let (host, after) = rest.split_at(end + 1);
            if subdomains || ipv6(host).is_none() {
                return Err(bad());
            }
            let port = match after.strip_prefix(':') {
                Some(port) => Some(port),
                None if after.is_empty() => None,
                None => return Err(bad()),
            };
            (host, port)
        } else {
            match rest.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (rest, None),
            }
        };
        if !host.starts_with('[') {
            let label_ok =
                |l: &str| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
            if !host.split('.').all(label_ok) {
                return Err(bad());
            }
        }
        let port = match port {
            None => Port::Default,
            Some("*") => Port::Any,
            Some(p) if !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) => {
                Port::Is(p.parse().map_err(|_| bad())?)
            }
            Some(_) => return Err(bad()),
        };
        Ok(Self {
            text: text.to_owned(),
            host: ipv6(host).unwrap_or_else(|| host.to_ascii_lowercase()),
            subdomains,
            port,
        })
    }

    /// Whether a request to `url` goes to a host this pattern names.
    pub fn matches(&self, url: &str) -> bool {
        let Some((host, port)) = host_and_port(url) else {
            return false;
        };
        let host_ok = if self.subdomains {
            host.strip_suffix(self.host.as_str())
                .is_some_and(|sub| sub.len() > 1 && sub.ends_with('.'))
        } else {
            host == self.host
        };
        let port_ok = match self.port {
            Port::Any => true,
            Port::Is(p) => port == Some(p),
            Port::Default => port.is_some() && port == default_port(url),
        };
        host_ok && port_ok
    }
}

/// The host (lower case, IPv6 in brackets) and port of an absolute URL,
/// with the scheme's default port filled in where it has one. `url` is the
/// URL as the browser serialises it (as BiDi reports it), so it needs no
/// further normalising.
pub fn host_and_port(url: &str) -> Option<(String, Option<u16>)> {
    let (_, rest) = url.split_once("://")?;
    let scheme = &url[..url.find("://")?];
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let (host, after) = authority.split_at(close + 1);
        if !after.is_empty() && !after.starts_with(':') {
            return None;
        }
        (host, after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return None;
    }
    let port = match port {
        Some(p) if !p.is_empty() => Some(p.parse().ok()?),
        _ => default_port(url),
    };
    let host = if host.starts_with('[') {
        ipv6(host)?
    } else {
        host.to_ascii_lowercase()
    };
    Some((host, port))
}

/// A bracketed IPv6 address in its canonical form (`[::1]`), or `None`
/// when `host` is not one.
fn ipv6(host: &str) -> Option<String> {
    let inner = host.strip_prefix('[')?.strip_suffix(']')?;
    let addr: std::net::Ipv6Addr = inner.parse().ok()?;
    Some(format!("[{addr}]"))
}

/// The default port of a URL's scheme, where it has one.
fn default_port(url: &str) -> Option<u16> {
    let scheme = url.split_once(':')?.0.to_ascii_lowercase();
    match scheme.as_str() {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        _ => None,
    }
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
    fn ipv6_hosts_compare_as_addresses() {
        assert!(p("[0:0:0:0:0:0:0:1]:8080").matches("http://[::1]:8080/"));
        assert!(p("[::1]").matches("http://[::1]/"));
        assert!(p("[::1]:*").matches("http://[0::1]:9/"));
        assert_eq!(host_and_port("http://[::1]junk/"), None);
        for bad in ["[:::]", "[1.2.3.4]", "[::1]x"] {
            assert_eq!(
                HostPattern::parse(bad),
                Err(WorldError::BadHost(bad.into())),
                "{bad}"
            );
        }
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
