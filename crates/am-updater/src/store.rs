//! Versioned installs: `<base>\<version dir>\...`, one folder per version,
//! and `state.toml` naming the current one.
//!
//! An install is extracted into `.staging-<dir>` and renamed into place
//! only when complete. Activating a version only rewrites `state.toml`;
//! rolling back activates the version used before. Folders are never
//! shared between versions, so user data must live outside them (the
//! launcher points larp's data and cache at their own folders).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, io_err};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledVersion {
    pub tag: String,
    /// Folder name under the store.
    pub dir: String,
    /// Path inside `dir` of the install's root (archives often wrap
    /// everything in one top folder).
    pub root: String,
    pub published_at: Option<String>,
    pub sha256: Option<String>,
    pub installed_unix: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub current: Option<String>,
    /// Tags activated before, most recent last.
    #[serde(default)]
    pub history: Vec<String>,
    #[serde(default)]
    pub versions: Vec<InstalledVersion>,
}

pub struct Store {
    base: PathBuf,
}

/// Archive metadata recorded with an install.
pub struct Source<'a> {
    pub tag: &'a str,
    pub published_at: Option<&'a str>,
    pub sha256: Option<&'a str>,
}

impl Store {
    pub fn open(base: impl Into<PathBuf>) -> Self {
        Self { base: base.into() }
    }

    fn state_path(&self) -> PathBuf {
        self.base.join("state.toml")
    }

    pub fn state(&self) -> Result<State> {
        let p = self.state_path();
        match std::fs::read_to_string(&p) {
            Ok(t) => toml::from_str(&t).map_err(|e| Error::State(format!("{}: {e}", p.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(Error::Io { path: p, source: e }),
        }
    }

    fn save(&self, s: &State) -> Result<()> {
        let text = toml::to_string_pretty(s).map_err(|e| Error::State(e.to_string()))?;
        Ok(am_shared::fsx::write_atomic(
            &self.state_path(),
            text.as_bytes(),
        )?)
    }

    pub fn current(&self) -> Result<Option<(InstalledVersion, PathBuf)>> {
        let s = self.state()?;
        Ok(s.current.as_ref().and_then(|t| self.lookup(&s, t)))
    }

    fn lookup(&self, s: &State, tag: &str) -> Option<(InstalledVersion, PathBuf)> {
        let v = s.versions.iter().find(|v| v.tag == tag)?;
        let root = self.base.join(&v.dir).join(&v.root);
        root.is_dir().then(|| (v.clone(), root))
    }

    /// Extracts `zip` as version `src.tag`. `find_root` gets the extracted
    /// folder and returns the install root inside it, or `None` if the
    /// archive is not what was expected (then nothing is kept).
    pub fn install_zip(
        &self,
        zip: &Path,
        src: Source<'_>,
        find_root: impl Fn(&Path) -> Option<PathBuf>,
    ) -> Result<InstalledVersion> {
        let dir = sanitize(src.tag);
        let staging = self.base.join(format!(".staging-{dir}"));
        let target = self.base.join(&dir);
        if staging.exists() {
            std::fs::remove_dir_all(&staging).map_err(io_err(&staging))?;
        }
        std::fs::create_dir_all(&staging).map_err(io_err(&staging))?;
        let cleanup = |e: Error| {
            let _ = std::fs::remove_dir_all(&staging);
            e
        };
        extract(zip, &staging).map_err(cleanup)?;
        let root = find_root(&staging)
            .ok_or_else(|| {
                Error::Archive(format!(
                    "{} does not contain the expected files",
                    zip.display()
                ))
            })
            .map_err(cleanup)?;
        let root_rel = root
            .strip_prefix(&staging)
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .into_owned();

        let mut state = self.state()?;
        if target.exists() {
            if state.current.as_deref() == Some(src.tag) {
                let _ = std::fs::remove_dir_all(&staging);
                return Err(Error::State(format!("{} is installed and in use", src.tag)));
            }
            std::fs::remove_dir_all(&target).map_err(io_err(&target))?;
        }
        std::fs::rename(&staging, &target).map_err(io_err(&target))?;
        let v = InstalledVersion {
            tag: src.tag.to_owned(),
            dir,
            root: root_rel,
            published_at: src.published_at.map(str::to_owned),
            sha256: src.sha256.map(str::to_owned),
            installed_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
        };
        state.versions.retain(|o| o.tag != v.tag);
        state.versions.push(v.clone());
        self.save(&state)?;
        Ok(v)
    }

    pub fn activate(&self, tag: &str) -> Result<()> {
        let mut s = self.state()?;
        if self.lookup(&s, tag).is_none() {
            return Err(Error::State(format!("{tag} is not installed")));
        }
        if let Some(prev) = s.current.replace(tag.to_owned())
            && prev != tag
        {
            s.history.retain(|t| t != &prev);
            s.history.push(prev);
        }
        s.history.retain(|t| t != tag);
        self.save(&s)
    }

    /// Activates the version used before the current one that is still
    /// installed. Returns its tag.
    pub fn rollback(&self) -> Result<String> {
        let mut s = self.state()?;
        while let Some(prev) = s.history.pop() {
            if self.lookup(&s, &prev).is_some() {
                let cur = s.current.replace(prev.clone());
                // The version rolled away from is not offered again by a
                // second rollback.
                let _ = cur;
                self.save(&s)?;
                return Ok(prev);
            }
        }
        Err(Error::State("no earlier version is installed".into()))
    }

    /// Deletes installed versions beyond the current one and the `keep`
    /// most recently used others.
    pub fn prune(&self, keep: usize) -> Result<Vec<String>> {
        let mut s = self.state()?;
        let mut keep_tags: Vec<String> = s.history.iter().rev().take(keep).cloned().collect();
        keep_tags.extend(s.current.clone());
        let mut removed = Vec::new();
        for v in s.versions.clone() {
            if !keep_tags.contains(&v.tag) {
                let dir = self.base.join(&v.dir);
                if dir.exists() {
                    std::fs::remove_dir_all(&dir).map_err(io_err(&dir))?;
                }
                removed.push(v.tag);
            }
        }
        s.versions.retain(|v| keep_tags.contains(&v.tag));
        s.history.retain(|t| keep_tags.contains(t));
        self.save(&s)?;
        Ok(removed)
    }
}

/// A folder name from a tag: anything but `[A-Za-z0-9._-]` becomes `_`.
pub fn sanitize(tag: &str) -> String {
    let s: String = tag
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.chars().all(|c| c == '.') {
        "_".into()
    } else {
        s
    }
}

/// Extracts every entry; an entry whose path would leave `out` (absolute,
/// `..`) fails the whole archive.
pub fn extract(zip: &Path, out: &Path) -> Result<()> {
    let f = std::fs::File::open(zip).map_err(io_err(zip))?;
    let mut archive = zip::ZipArchive::new(std::io::BufReader::new(f))
        .map_err(|e| Error::Archive(e.to_string()))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| Error::Archive(e.to_string()))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| Error::Archive(format!("unsafe path in archive: {}", entry.name())))?;
        let path = out.join(rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&path).map_err(io_err(&path))?;
            continue;
        }
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(io_err(p))?;
        }
        let mut file = std::fs::File::create(&path).map_err(io_err(&path))?;
        std::io::copy(&mut entry, &mut file).map_err(io_err(&path))?;
    }
    Ok(())
}

/// The folder at most `depth` levels down that contains `rel` (e.g.
/// `bin/larp.exe`).
pub fn find_containing(dir: &Path, rel: &str, depth: usize) -> Option<PathBuf> {
    if dir.join(rel).is_file() {
        return Some(dir.to_owned());
    }
    if depth == 0 {
        return None;
    }
    let mut subs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    subs.sort();
    subs.iter().find_map(|s| find_containing(s, rel, depth - 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        for (name, data) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    fn larp_root(p: &Path) -> Option<PathBuf> {
        find_containing(p, "bin/larp.exe", 2)
    }

    #[test]
    fn install_activate_update_and_roll_back() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("amd"));
        for tag in ["v1", "v2"] {
            let zip = tmp.path().join(format!("{tag}.zip"));
            make_zip(
                &zip,
                &[
                    (&format!("Larp-{tag}/bin/larp.exe"), tag.as_bytes()),
                    ("Larp-x/README.txt", b"r"),
                ],
            );
            let v = store
                .install_zip(
                    &zip,
                    Source {
                        tag,
                        published_at: None,
                        sha256: None,
                    },
                    larp_root,
                )
                .unwrap();
            assert_eq!(v.root, format!("Larp-{tag}"));
            store.activate(tag).unwrap();
        }
        let (v, root) = store.current().unwrap().unwrap();
        assert_eq!(v.tag, "v2");
        assert_eq!(std::fs::read(root.join("bin/larp.exe")).unwrap(), b"v2");
        assert_eq!(store.rollback().unwrap(), "v1");
        assert_eq!(store.current().unwrap().unwrap().0.tag, "v1");
        assert!(store.rollback().is_err());
    }

    #[test]
    fn a_bad_archive_leaves_the_current_install_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("amd"));
        let good = tmp.path().join("good.zip");
        make_zip(&good, &[("bin/larp.exe", b"ok")]);
        store
            .install_zip(
                &good,
                Source {
                    tag: "good",
                    published_at: None,
                    sha256: None,
                },
                larp_root,
            )
            .unwrap();
        store.activate("good").unwrap();

        let wrong = tmp.path().join("wrong.zip");
        make_zip(&wrong, &[("something/else.txt", b"?")]);
        assert!(
            store
                .install_zip(
                    &wrong,
                    Source {
                        tag: "wrong",
                        published_at: None,
                        sha256: None
                    },
                    larp_root
                )
                .is_err()
        );
        assert!(!tmp.path().join("amd/.staging-wrong").exists());
        assert_eq!(store.current().unwrap().unwrap().0.tag, "good");
        // The version in use cannot be overwritten in place.
        assert!(
            store
                .install_zip(
                    &good,
                    Source {
                        tag: "good",
                        published_at: None,
                        sha256: None
                    },
                    larp_root
                )
                .is_err()
        );
    }

    #[test]
    fn zip_slip_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("evil.zip");
        make_zip(&zip, &[("../../escaped.txt", b"x")]);
        assert!(extract(&zip, &tmp.path().join("out")).is_err());
        assert!(!tmp.path().join("escaped.txt").exists());
    }

    #[test]
    fn prune_keeps_current_and_recent() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::open(tmp.path().join("s"));
        for tag in ["a", "b", "c", "d"] {
            let zip = tmp.path().join(format!("{tag}.zip"));
            make_zip(&zip, &[("bin/larp.exe", b"x")]);
            store
                .install_zip(
                    &zip,
                    Source {
                        tag,
                        published_at: None,
                        sha256: None,
                    },
                    larp_root,
                )
                .unwrap();
            store.activate(tag).unwrap();
        }
        let removed = store.prune(1).unwrap();
        assert_eq!(removed, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(store.rollback().unwrap(), "c");
    }

    #[test]
    fn tags_become_safe_folder_names() {
        assert_eq!(sanitize("v2026.12.06-amd-4.5.1"), "v2026.12.06-amd-4.5.1");
        assert_eq!(sanitize("../x y"), ".._x_y");
        assert_eq!(sanitize(".."), "_");
    }
}
