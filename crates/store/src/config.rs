use std::io::ErrorKind;
use std::num::NonZeroU16;
use std::path::Path;

use crate::{Backend, Error, Result};

/// The file in a server's profile that says how it runs.
const CONFIG: &str = "merle.conf";

/// How a server runs, from the `name = value` lines of its `merle.conf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerConfig {
    /// How the profile is unlocked: with the TPM2 unless `unlock` says otherwise.
    pub unlock: Backend,
    /// The loopback port that `mcp-port` opens for agents on this machine.
    pub mcp_port: Option<NonZeroU16>,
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
                _ => return Err(refused("a line is unlock = <how> or mcp-port = <port>")),
            };
            if twice {
                return Err(refused(&format!("{name} is there twice")));
            }
        }
        Ok(ServerConfig {
            unlock: unlock.unwrap_or(Backend::Tpm2),
            mcp_port,
        })
    }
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
}
