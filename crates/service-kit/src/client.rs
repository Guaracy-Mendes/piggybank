//! The caller's address behind trusted proxies (ADR 0003, P7).
//!
//! In Kubernetes every request reaches a domain service through the gateway, a BFF and the API router, so the TCP
//! peer is always a proxy. `X-Forwarded-For` is believed only when the peer is one of `BANK_TRUSTED_PROXIES`
//! (comma-separated CIDRs such as `10.244.0.0/16`), and then the right-most address that is not itself a trusted proxy
//! is the client: entries to its left were written by the client and cannot be trusted. With no trusted proxies (the
//! default, and the loopback Compose stack) the peer is the client, exactly as before.
use axum::http::HeaderMap;
use std::net::IpAddr;

/// One CIDR block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    network: IpAddr,
    prefix: u8,
}

impl Cidr {
    pub fn parse(text: &str) -> Option<Cidr> {
        let (address, prefix) = match text.trim().split_once('/') {
            Some((address, prefix)) => (address, Some(prefix)),
            None => (text.trim(), None),
        };
        let network: IpAddr = address.parse().ok()?;
        let width = if network.is_ipv4() { 32 } else { 128 };
        let prefix = match prefix {
            Some(p) => p.parse::<u8>().ok().filter(|p| *p <= width)?,
            None => width,
        };
        Some(Cidr { network, prefix })
    }

    pub fn contains(&self, address: IpAddr) -> bool {
        let address = canonical(address);
        match (self.network, address) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(network) & mask == u32::from(address) & mask
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(network) & mask == u128::from(address) & mask
            }
            _ => false,
        }
    }
}

/// IPv4-mapped IPv6 addresses (`::ffff:10.0.0.1`) compare as IPv4.
fn canonical(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(address),
        v4 => v4,
    }
}

/// `BANK_TRUSTED_PROXIES`, parsed once by the caller. A malformed entry is an error, never silently ignored.
pub fn trusted_proxies() -> Result<Vec<Cidr>, String> {
    match std::env::var("BANK_TRUSTED_PROXIES") {
        Ok(value) if !value.trim().is_empty() => value
            .split(',')
            .filter(|entry| !entry.trim().is_empty())
            .map(|entry| {
                Cidr::parse(entry)
                    .ok_or_else(|| format!("BANK_TRUSTED_PROXIES: invalid CIDR {entry:?}"))
            })
            .collect(),
        _ => Ok(Vec::new()),
    }
}

/// The client address for a request that arrived from `peer`.
pub fn client_address(peer: IpAddr, headers: &HeaderMap, trusted: &[Cidr]) -> IpAddr {
    let peer = canonical(peer);
    let is_trusted = |address: IpAddr| trusted.iter().any(|cidr| cidr.contains(address));
    if !is_trusted(peer) {
        return peer;
    }
    let mut chain: Vec<IpAddr> = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        let Ok(text) = value.to_str() else {
            return peer;
        };
        for entry in text.split(',') {
            match entry.trim().parse::<IpAddr>() {
                Ok(address) => chain.push(canonical(address)),
                // A malformed hop means the chain cannot be read; fall back to the proxy itself.
                Err(_) => return peer,
            }
        }
    }
    chain
        .iter()
        .rev()
        .copied()
        .find(|address| !is_trusted(*address))
        .or_else(|| chain.first().copied())
        .unwrap_or(peer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(xff: &[&str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for value in xff {
            map.append("x-forwarded-for", HeaderValue::from_str(value).unwrap());
        }
        map
    }
    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn cidrs_match_their_blocks_only() {
        let pods = Cidr::parse("10.244.0.0/16").unwrap();
        assert!(pods.contains(ip("10.244.3.7")));
        assert!(!pods.contains(ip("10.245.0.1")));
        assert!(pods.contains(ip("::ffff:10.244.0.9")));
        assert!(Cidr::parse("::1").unwrap().contains(ip("::1")));
        assert!(
            Cidr::parse("0.0.0.0/0")
                .unwrap()
                .contains(ip("203.0.113.9"))
        );
        for bad in ["10.0.0.0/33", "not-an-ip", "10.0.0.0/x", "::/129"] {
            assert_eq!(Cidr::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn without_trusted_proxies_the_peer_is_the_client() {
        let forged = headers(&["198.51.100.7"]);
        assert_eq!(
            client_address(ip("10.244.0.5"), &forged, &[]),
            ip("10.244.0.5")
        );
    }

    #[test]
    fn an_untrusted_peer_cannot_claim_another_address() {
        let trusted = [Cidr::parse("10.244.0.0/16").unwrap()];
        assert_eq!(
            client_address(ip("192.0.2.1"), &headers(&["198.51.100.7"]), &trusted),
            ip("192.0.2.1")
        );
    }

    #[test]
    fn the_right_most_untrusted_hop_is_the_client() {
        let trusted = [Cidr::parse("10.244.0.0/16").unwrap()];
        // The client prepended a forged entry; the gateway appended the real address; a BFF hop is trusted.
        let chain = headers(&["203.0.113.66, 192.0.2.10", "10.244.0.12"]);
        assert_eq!(
            client_address(ip("10.244.0.20"), &chain, &trusted),
            ip("192.0.2.10")
        );
        // Every hop trusted: the left-most is the origin.
        assert_eq!(
            client_address(ip("10.244.0.20"), &headers(&["10.244.0.3"]), &trusted),
            ip("10.244.0.3")
        );
        // No header from a trusted proxy: the proxy is all we know.
        assert_eq!(
            client_address(ip("10.244.0.20"), &HeaderMap::new(), &trusted),
            ip("10.244.0.20")
        );
        // A malformed chain is not believed.
        assert_eq!(
            client_address(ip("10.244.0.20"), &headers(&["garbage"]), &trusted),
            ip("10.244.0.20")
        );
    }
}
