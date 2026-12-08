//! Server certificate pins the client has accepted (trust on first use).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Fingerprint, Result};

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct KnownServers {
    /// Address -> hex fingerprint.
    #[serde(default)]
    servers: BTreeMap<String, String>,
    #[serde(skip)]
    path: PathBuf,
}

impl KnownServers {
    pub fn load(path: &Path) -> Result<Self> {
        let mut k: KnownServers = match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t)
                .map_err(|e| Error::Identity(format!("{}: {e}", path.display())))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(source) => {
                return Err(Error::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        };
        k.path = path.to_owned();
        Ok(k)
    }

    pub fn get(&self, addr: &str) -> Option<Fingerprint> {
        let h = self.servers.get(addr)?;
        let v = hex::decode(h).ok()?;
        v.try_into().ok()
    }

    pub fn pin(&mut self, addr: &str, fp: &Fingerprint) -> Result<()> {
        self.servers.insert(addr.to_owned(), hex::encode(fp));
        let text = toml::to_string_pretty(self).map_err(|e| Error::Identity(e.to_string()))?;
        am_shared::fsx::write_atomic(&self.path, text.as_bytes())
            .map_err(|e| Error::Identity(e.to_string()))
    }

    pub fn forget(&mut self, addr: &str) -> Result<bool> {
        let had = self.servers.remove(addr).is_some();
        let text = toml::to_string_pretty(self).map_err(|e| Error::Identity(e.to_string()))?;
        am_shared::fsx::write_atomic(&self.path, text.as_bytes())
            .map_err(|e| Error::Identity(e.to_string()))?;
        Ok(had)
    }
}
