//! An HTTP client for addresses strangers choose: the remote content of a mail, or the domain of an email
//! address.

use std::net::IpAddr;

use ureq::config::{Config, ConfigBuilder};
use ureq::http::Uri;
use ureq::typestate::AgentScope;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Resolves names to public addresses only, so a stranger can't make Merle reach the machine
/// itself, the local network or a cloud metadata service. The connection goes to the addresses
/// checked here, so a second lookup can't rebind the name to a private one.
#[derive(Debug)]
struct PublicResolver {
    names: DefaultResolver,
    loopback: bool,
}

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let mut public = self.empty();
        for address in &self.names.resolve(uri, config, timeout)? {
            let ip = address.ip();
            if is_public(ip) || (self.loopback && ip.is_loopback()) {
                public.push(*address);
            }
        }
        if public.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(public)
    }
}

/// Not loopback, private, shared (CGNAT), link-local, documentation, multicast, broadcast or
/// otherwise reserved, as IANA's special-purpose registries list them.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_documentation()
                || ip.is_multicast()
                || ip.is_broadcast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(v4) => is_public(IpAddr::V4(v4)),
            None => {
                let [first, second, ..] = ip.segments();
                !(ip.is_multicast()
                    || ip.is_unique_local()
                    || ip.is_unicast_link_local()
                    || (first == 0x2001 && second == 0x0db8)
                    || (first == 0x0064 && second == 0xff9b)
                    || first == 0)
            }
        },
    }
}

/// An HTTP client that only reaches public addresses, redirects included, and this machine's own when
/// `loopback` says so, as for tests. It ignores the environment's proxy: a proxy resolves the target
/// itself, past the resolver's check.
pub fn agent(config: ConfigBuilder<AgentScope>, loopback: bool) -> ureq::Agent {
    ureq::Agent::with_parts(
        config.proxy(None).build(),
        DefaultConnector::default(),
        PublicResolver {
            names: DefaultResolver::default(),
            loopback,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_addresses_are_reachable() {
        let reachable: Vec<bool> = [
            "93.184.215.14",
            "2606:4700::6810:84e5",
            "127.0.0.1",
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "::1",
            "fd00::1",
            "fe80::1",
            "::ffff:192.168.1.1",
        ]
        .iter()
        .map(|ip| is_public(ip.parse().unwrap()))
        .collect();
        assert_eq!(
            reachable,
            [
                true, true, false, false, false, false, false, false, false, false, false, false, false,
                false
            ]
        );
    }
}
