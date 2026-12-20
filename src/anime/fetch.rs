//! Fetching an address that an extension gave. Such an address is a stranger's: it must never
//! make hondana reach this machine or the network it is in. The check is made on the addresses
//! the connection is about to use, so a name cannot pass it and then point elsewhere, and
//! redirects are followed here, one at a time, through the same check.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ureq::config::Config;
use ureq::http::{HeaderValue, Response, Uri};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};
use ureq::{Agent, Body};

const REDIRECTS: usize = 5;

/// Which addresses may be connected to.
pub(super) type Allow = Arc<dyn Fn(SocketAddr) -> bool + Send + Sync>;

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..128).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..32).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

/// Only ordinary global unicast. Everything else (loopback, link and site local, unique local,
/// multicast, and the forms that carry an IPv4 address inside) is outside 2000::/3 or listed.
fn public_v6(ip: Ipv6Addr) -> bool {
    let [a, b, ..] = ip.segments();
    (a & 0xe000) == 0x2000
        && !(a == 0x2001 && (b < 0x0200 || b == 0x0db8))
        && a != 0x2002
        && !(a == 0x3fff && b < 0x1000)
}

pub(super) fn public(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

/// Looks names up as usual and drops every address that is not allowed.
struct Guarded(DefaultResolver, Allow);

impl fmt::Debug for Guarded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Guarded")
    }
}

impl Resolver for Guarded {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let found = self.0.resolve(uri, config, timeout)?;
        let mut kept = self.empty();
        for address in found.iter().filter(|a| (self.1)(**a)) {
            kept.push(*address);
        }
        if kept.is_empty() {
            return Err(ureq::Error::Io(std::io::Error::other(
                "not a public address",
            )));
        }
        Ok(kept)
    }
}

/// The address as it may be asked for: http or https, with no user name in it.
pub(super) fn web_address(url: &str) -> Result<Uri> {
    // Sources hand out links with spaces and Japanese in them.
    let escaped: String = url
        .trim()
        .bytes()
        .map(|b| match b {
            0x21..=0x7e => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let uri: Uri = escaped.parse().context("not an address")?;
    let web = matches!(uri.scheme_str(), Some("http" | "https"));
    match uri.authority() {
        Some(at) if web && !at.as_str().contains('@') => Ok(uri),
        _ => bail!("not a web address"),
    }
}

/// Where a redirect from `base` to `location` goes.
fn join(base: &Uri, location: &str) -> String {
    let scheme = base.scheme_str().unwrap_or("https");
    let host = base.authority().map_or("", |a| a.as_str());
    let has_scheme = location.split_once(':').is_some_and(|(s, _)| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
    });
    if has_scheme {
        location.to_owned()
    } else if location.starts_with("//") {
        format!("{scheme}:{location}")
    } else if location.starts_with('/') {
        format!("{scheme}://{host}{location}")
    } else if location.starts_with('?') {
        format!("{scheme}://{host}{}{location}", base.path())
    } else {
        let folder = base.path().rsplit_once('/').map_or("", |p| p.0);
        format!("{scheme}://{host}{folder}/{location}")
    }
}

pub(super) struct Fetcher(Agent);

impl Fetcher {
    pub(super) fn new(allow: Allow) -> Self {
        let config = Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(60)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .max_redirects(0)
            .http_status_as_error(false)
            // A proxy would do the connecting, out of reach of the check.
            .proxy(None)
            .build();
        Self(Agent::with_parts(
            config,
            DefaultConnector::default(),
            Guarded(DefaultResolver::default(), allow),
        ))
    }

    /// Only public addresses.
    pub(super) fn public() -> Self {
        Self::new(Arc::new(|a: SocketAddr| public(a.ip())))
    }

    /// A GET that follows redirects. `headers` are sent on every step.
    pub(super) fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response<Body>> {
        let mut uri = web_address(url)?;
        for _ in 0..=REDIRECTS {
            let mut request = self
                .0
                .get(uri.clone())
                .header("accept-encoding", "identity");
            for &(name, value) in headers {
                if let Ok(value) = HeaderValue::from_str(value) {
                    request = request.header(name, value);
                }
            }
            let response = request.call()?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                return Ok(response);
            }
            let location = response
                .headers()
                .get("location")
                .and_then(|v| std::str::from_utf8(v.as_bytes()).ok())
                .context("a redirect that leads nowhere")?;
            uri = web_address(&join(&uri, location))?;
        }
        bail!("too many redirects")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses() {
        for bad in [
            "0.0.0.0",
            "127.0.0.1",
            "127.9.9.9",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "172.16.0.1",
            "172.31.255.255",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001::1",
            "2001:db8::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
        ] {
            assert!(!public(bad.parse().unwrap()), "{bad}");
        }
        assert!(!public(Ipv4Addr::new(10, 1, 2, 3).into()));
        assert!(!public(Ipv4Addr::new(192, 168, 1, 1).into()));
        for good in [
            "1.1.1.1",
            "93.184.216.34",
            "100.63.0.1",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "::ffff:1.1.1.1",
        ] {
            assert!(public(good.parse().unwrap()), "{good}");
        }
    }

    /// Names and odd spellings are judged by the address they come to.
    #[test]
    fn the_address_connected_to_is_what_counts() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let fetcher = Fetcher::public();
        for host in ["127.0.0.1", "localhost", "2130706433", "0x7f.1", "[::1]"] {
            let url = format!("http://{host}:{port}/x");
            let refused = fetcher.get(&url, &[]).unwrap_err().to_string();
            assert!(refused.contains("not a public address"), "{url}: {refused}");
        }
        assert!(listener.accept().is_err(), "nothing was connected to");
    }

    #[test]
    fn web_addresses_and_redirects() {
        for bad in ["file:///etc/passwd", "ftp://h/x", "magnet:?xt=1", "/x", ""] {
            assert!(web_address(bad).is_err(), "{bad}");
        }
        assert!(web_address("http://user@host/x").is_err());
        assert!(web_address("https://host/一 話.mp4?a=1&b=[2]").is_ok());
        let base = web_address("https://h.example/a/b?c").unwrap();
        for (location, to) in [
            ("http://o.example/x", "http://o.example/x"),
            ("//o.example/x", "https://o.example/x"),
            ("/x", "https://h.example/x"),
            ("x?y", "https://h.example/a/x?y"),
            ("?y", "https://h.example/a/b?y"),
        ] {
            assert_eq!(join(&base, location), to);
        }
    }
}
