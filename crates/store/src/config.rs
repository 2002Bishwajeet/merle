use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::num::NonZeroU16;
use std::path::Path;

use crate::{Backend, Error, Result};

/// The file in a server's profile that says how it runs.
const CONFIG: &str = "merle.conf";

/// How a server runs, from the `name = value` lines of its `merle.conf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// How the profile is unlocked: with the TPM2 unless `unlock` says otherwise.
    pub unlock: Backend,
    /// The loopback port that `mcp-port` opens for agents on this machine.
    pub mcp_port: Option<NonZeroU16>,
    /// How agents elsewhere reach the server, which `public-port`, `public-host` and `gateway` say together.
    pub public: Option<PublicEndpoint>,
}

/// The way in for agents elsewhere: a gateway on this machine that has the certificate and forwards here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicEndpoint {
    /// The loopback port the gateway forwards to.
    pub port: NonZeroU16,
    /// The name of the server in its address, with the port when it isn't 443.
    pub host: String,
    /// The address the gateway connects from (docs/SECURITY-SERVER.md, NET-5).
    pub gateway: Ipv4Addr,
}

impl ServerConfig {
    /// The configuration in the profile `directory`. Anything in it that isn't known is refused, as the owner
    /// meant something by it.
    pub fn read(directory: &Path) -> Result<ServerConfig> {
        let path = directory.join(CONFIG);
        let refused = |why: &str| Error::Config(format!("{}: {why}", path.display()));
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(refused(&error.to_string())),
        };
        let (mut unlock, mut mcp_port) = (None, None);
        let (mut public_port, mut public_host, mut gateway) = (None, None, None);
        let lines = text.lines().map(str::trim);
        for line in lines.filter(|line| !line.is_empty() && !line.starts_with('#')) {
            let (name, value) = line.split_once('=').unwrap_or((line, ""));
            let (name, value) = (name.trim(), value.trim());
            let twice = match name {
                "unlock" => match value.parse() {
                    Ok(how @ (Backend::Tpm2 | Backend::DeviceUnlock)) => unlock.replace(how).is_some(),
                    _ => return Err(refused("unlock is tpm2 or device-unlock")),
                },
                "mcp-port" => match value.parse() {
                    Ok(port) => mcp_port.replace(port).is_some(),
                    Err(_) => return Err(refused("mcp-port is a number from 1 to 65535")),
                },
                "public-port" => match value.parse() {
                    Ok(port) => public_port.replace(port).is_some(),
                    Err(_) => return Err(refused("public-port is a number from 1 to 65535")),
                },
                "public-host" => match public_name(value) {
                    Some(host) => public_host.replace(host).is_some(),
                    None => {
                        return Err(refused(
                            "public-host is a name such as mail.example.com, with its port unless that is 443",
                        ));
                    }
                },
                "gateway" => match value.parse::<Ipv4Addr>() {
                    Ok(address) if address.is_loopback() => gateway.replace(address).is_some(),
                    _ => {
                        return Err(refused(
                            "gateway is the loopback address the gateway connects from",
                        ));
                    }
                },
                _ => {
                    return Err(refused(
                        "a line is <name> = <value>, for unlock, mcp-port, public-port, public-host or gateway",
                    ));
                }
            };
            if twice {
                return Err(refused(&format!("{name} is there twice")));
            }
        }
        let public = match (public_port, public_host, gateway) {
            (Some(port), Some(host), Some(gateway)) => Some(PublicEndpoint { port, host, gateway }),
            (None, None, None) => None,
            _ => return Err(refused("public-port, public-host and gateway go together")),
        };
        Ok(ServerConfig {
            unlock: unlock.unwrap_or(Backend::Tpm2),
            mcp_port,
            public,
        })
    }
}

/// `host` as browsers write it, if it is a name and not an address, which can't have passkeys.
fn public_name(host: &str) -> Option<String> {
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let label = |label: &str| {
        !label.is_empty()
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    let last = name.rsplit('.').next()?;
    let port_fits = port.is_none_or(|port| {
        !port.starts_with(['0', '+']) && port.parse::<NonZeroU16>().is_ok_and(|port| port.get() != 443)
    });
    let is_name =
        name.len() <= 253 && name.split('.').all(label) && !last.bytes().all(|b| b.is_ascii_digit());
    (is_name && port_fits).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_for_agents_is_named_in_the_configuration() {
        let directory = tempfile::tempdir().unwrap();
        let port = |text| {
            std::fs::write(directory.path().join(CONFIG), text).unwrap();
            let read = ServerConfig::read(directory.path());
            read.ok().map(|config| config.mcp_port.map(NonZeroU16::get))
        };
        assert_eq!(port(""), Some(None));
        assert_eq!(port("unlock = tpm2\nmcp-port = 8025\n"), Some(Some(8025)));
        for text in [
            "mcp-port",
            "mcp-port = 0",
            "mcp-port = 65536",
            "mcp-port = 0.0.0.0:8025",
            "mcp-port = 8025\nmcp-port = 8026",
            "mcp-address = 0.0.0.0",
        ] {
            assert_eq!(port(text), None, "{text}");
        }
    }

    #[test]
    fn the_public_endpoint_needs_its_name_and_its_gateway() {
        let directory = tempfile::tempdir().unwrap();
        let read = |text: &str| {
            std::fs::write(directory.path().join(CONFIG), text).unwrap();
            ServerConfig::read(directory.path()).map(|config| config.public)
        };
        let whole = |host: &str| format!("public-port = 8026\npublic-host = {host}\ngateway = 127.0.0.1\n");
        for (host, read_as) in [
            ("mail.example.com", "mail.example.com"),
            ("Mail.Example.com:8443", "mail.example.com:8443"),
            ("localhost:4000", "localhost:4000"),
        ] {
            let public = read(&whole(host)).unwrap().unwrap();
            assert_eq!((&*public.host, public.port.get()), (read_as, 8026));
            assert_eq!(public.gateway, Ipv4Addr::LOCALHOST);
        }
        for host in [
            "",
            "https://mail.example.com",
            "mail.example.com/mcp",
            "mail.example.com:443",
            "mail.example.com:0",
            "mail.example.com:+80",
            "mail.example.com.",
            "mail_1.example.com",
            "-mail.example.com",
            "192.0.2.1",
            "[::1]",
            "owner@mail.example.com",
        ] {
            assert!(read(&whole(host)).is_err(), "{host}");
        }
        let all = whole("mail.example.com");
        for left_out in all.lines() {
            assert!(read(&all.replace(left_out, "")).is_err(), "without {left_out}");
        }
        for gateway in ["0.0.0.0", "192.0.2.1", "any"] {
            assert!(read(&all.replace("127.0.0.1", gateway)).is_err(), "{gateway}");
        }
    }
}
