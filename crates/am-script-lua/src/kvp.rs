//! Resource KVP: keys and values a server resource keeps across restarts
//! (`SetResourceKvp`, `GetResourceKvpString` and the rest). Each resource
//! has its own file, `<server>/data/kvp/<resource>.json`, written when
//! something changed ([`Kvp::flush`], every server tick) and on stop.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const KEY_MAX: usize = 256;
pub const VALUE_MAX: usize = 64 << 10;
/// All of one resource's keys and values together.
pub const TOTAL_MAX: usize = 8 << 20;

#[derive(Debug, Clone, PartialEq)]
pub enum KvpValue {
    Str(String),
    Int(i64),
    Float(f64),
}

impl KvpValue {
    fn size(&self) -> usize {
        match self {
            KvpValue::Str(s) => s.len(),
            _ => 8,
        }
    }
}

#[derive(Debug, Default)]
pub struct Kvp {
    /// None: kept in memory only (tests, tools).
    path: Option<PathBuf>,
    map: BTreeMap<String, KvpValue>,
    size: usize,
    dirty: bool,
}

impl Kvp {
    /// A resource's store backed by `path`, loaded if the file exists.
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let mut kvp = Kvp {
            path: Some(path.clone()),
            ..Default::default()
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(kvp),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let json: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        for (k, v) in json {
            let v = match v {
                serde_json::Value::String(s) => KvpValue::Str(s),
                serde_json::Value::Number(n) if n.is_i64() => {
                    KvpValue::Int(n.as_i64().unwrap_or(0))
                }
                serde_json::Value::Number(n) => KvpValue::Float(n.as_f64().unwrap_or(0.0)),
                _ => continue,
            };
            kvp.size += k.len() + v.size();
            kvp.map.insert(k, v);
        }
        Ok(kvp)
    }

    pub fn get(&self, key: &str) -> Option<&KvpValue> {
        self.map.get(key)
    }

    pub fn set(&mut self, key: &str, value: KvpValue) -> Result<(), String> {
        if key.is_empty() || key.len() > KEY_MAX {
            return Err("KVP key must be 1 to 256 bytes".into());
        }
        if value.size() > VALUE_MAX {
            return Err("KVP value too large (64 KiB at most)".into());
        }
        if let KvpValue::Float(f) = value
            && !f.is_finite()
        {
            return Err("KVP floats must be finite".into());
        }
        let old = self.map.get(key).map_or(0, |v| key.len() + v.size());
        let size = self.size - old + key.len() + value.size();
        if size > TOTAL_MAX {
            return Err("resource KVP full (8 MiB)".into());
        }
        if self.map.get(key) != Some(&value) {
            self.map.insert(key.to_owned(), value);
            self.size = size;
            self.dirty = true;
        }
        Ok(())
    }

    pub fn delete(&mut self, key: &str) {
        if let Some(v) = self.map.remove(key) {
            self.size -= key.len() + v.size();
            self.dirty = true;
        }
    }

    /// Keys starting with `prefix`, sorted.
    pub fn keys(&self, prefix: &str) -> Vec<String> {
        self.map
            .range(prefix.to_owned()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Writes the file if anything changed (through a temporary file, so a
    /// crash leaves the old or the new one, never half).
    pub fn flush(&mut self) -> Result<(), String> {
        let Some(path) = self.path.as_ref().filter(|_| self.dirty) else {
            return Ok(());
        };
        let json: serde_json::Map<String, serde_json::Value> = self
            .map
            .iter()
            .map(|(k, v)| {
                let v = match v {
                    KvpValue::Str(s) => serde_json::Value::String(s.clone()),
                    KvpValue::Int(i) => serde_json::Value::from(*i),
                    KvpValue::Float(f) => serde_json::Value::from(*f),
                };
                (k.clone(), v)
            })
            .collect();
        write_atomic(
            path,
            serde_json::to_string_pretty(&json)
                .unwrap_or_default()
                .as_bytes(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))?;
        self.dirty = false;
        Ok(())
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kvp/bank.json");
        let mut k = Kvp::open(path.clone()).unwrap();
        k.set("cash:alice", KvpValue::Int(250)).unwrap();
        k.set("rate", KvpValue::Float(1.5)).unwrap();
        k.set("name", KvpValue::Str("First Bank".into())).unwrap();
        k.set("cash:bob", KvpValue::Int(10)).unwrap();
        k.delete("cash:bob");
        k.flush().unwrap();
        let k = Kvp::open(path).unwrap();
        assert_eq!(k.get("cash:alice"), Some(&KvpValue::Int(250)));
        assert_eq!(k.get("rate"), Some(&KvpValue::Float(1.5)));
        assert_eq!(k.get("name"), Some(&KvpValue::Str("First Bank".into())));
        assert_eq!(k.keys("cash:"), ["cash:alice"]);
    }

    #[test]
    fn limits_hold() {
        let mut k = Kvp::default();
        assert!(k.set("", KvpValue::Int(1)).is_err());
        assert!(k.set("x", KvpValue::Float(f64::NAN)).is_err());
        assert!(
            k.set("x", KvpValue::Str("a".repeat(VALUE_MAX + 1)))
                .is_err()
        );
        let big = "a".repeat(VALUE_MAX);
        let mut n = 0;
        while k.set(&format!("k{n}"), KvpValue::Str(big.clone())).is_ok() {
            n += 1;
        }
        // 8 MiB holds 127 values of 64 KiB with their keys.
        assert_eq!(n, 127);
        // Replacing a value counts only the difference.
        k.set("k0", KvpValue::Int(1)).unwrap();
        assert!(k.set(&format!("k{n}"), KvpValue::Str(big)).is_ok());
        // In memory only: flushing does nothing.
        k.flush().unwrap();
    }
}
