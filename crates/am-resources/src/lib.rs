//! Resources: a folder with a `resource.toml` and its scripts and files,
//! the unit servers start, stop and restart and clients download.
//!
//! ```toml
//! version = "1.0.0"
//! description = "Chat commands"
//! api = 1
//! dependencies = ["base"]
//!
//! [server]
//! scripts = ["server.lua"]
//! [client]
//! scripts = ["client.lua"]
//! files = ["ui/index.html"]
//! [shared]
//! scripts = ["shared.lua"]
//! [metadata]
//! spawnpoint = ["-1830.5, -2004.5, 4.9", "-1840, -2004.5, 4.9"]
//! ```
//!
//! Unlike FiveM's `fxmanifest.lua`, the manifest is data, not code: a
//! server reads it without running anything the resource's author wrote.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use am_protocol::{ClientResource, ResourceFile};
use serde::Deserialize;

/// The scripting API version this build provides.
pub const API_VERSION: u32 = 1;
pub const MANIFEST: &str = "resource.toml";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{resource}: {msg}")]
    Invalid { resource: String, msg: String },
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("dependency cycle through {0}")]
    Cycle(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Side {
    #[serde(default)]
    pub scripts: Vec<String>,
    /// Non-script files (UI pages, data) shipped with the side.
    #[serde(default)]
    pub files: Vec<String>,
    /// Client only: the HTML page shown over the game (must also be in
    /// `files`, with everything it loads).
    #[serde(default)]
    pub ui_page: Option<String>,
    /// Client only: a page shown full-screen while the game loads, in place
    /// of the built-in one (FiveM's `loadscreen`; must also be in `files`).
    #[serde(default)]
    pub loadscreen: Option<String>,
    /// Client only: the loading page stays up after the player is placed,
    /// until a client script calls `ShutdownLoadingScreenNui` (FiveM's
    /// `loadscreen_manual_shutdown 'yes'`).
    #[serde(default)]
    pub loadscreen_manual_shutdown: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default = "default_api")]
    pub api: u32,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub server: Side,
    #[serde(default)]
    pub client: Side,
    #[serde(default)]
    pub shared: Side,
    /// Free-form data for other resources (FiveM's metadata entries, read
    /// with `GetResourceMetadata`): a key holds one string or a list.
    #[serde(default)]
    pub metadata: BTreeMap<String, Metadata>,
}

/// One metadata key's values.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Metadata {
    One(String),
    Many(Vec<String>),
}

impl Metadata {
    pub fn values(&self) -> &[String] {
        match self {
            Self::One(v) => std::slice::from_ref(v),
            Self::Many(v) => v,
        }
    }
}

fn default_version() -> String {
    "0.0.0".into()
}
fn default_api() -> u32 {
    API_VERSION
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Lua,
    JavaScript,
    CSharp,
}

pub fn language_of(path: &str) -> Option<Language> {
    let ext = Path::new(path).extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "lua" => Some(Language::Lua),
        "js" | "mjs" => Some(Language::JavaScript),
        "dll" | "cs" => Some(Language::CSharp),
        _ => None,
    }
}

#[derive(Debug, Clone)]
pub struct Resource {
    pub name: String,
    pub dir: PathBuf,
    pub manifest: Manifest,
}

pub fn valid_resource_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// A path inside the resource: relative, forward or back slashes, no `..`.
fn safe_rel(p: &str) -> bool {
    let path = Path::new(p);
    !p.is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}

/// The largest file [`Resource::read_file`] reads.
pub const READ_FILE_MAX: u64 = 16 << 20;
/// The largest file [`Resource::write_file`] writes.
pub const WRITE_FILE_MAX: u64 = 16 << 20;

impl Resource {
    /// A file of the resource (FiveM's `LoadResourceFile`): a relative path
    /// that stays inside its folder, links included; `None` otherwise, or
    /// when it is missing or larger than [`READ_FILE_MAX`].
    pub fn read_file(&self, rel: &str) -> Option<Vec<u8>> {
        if !safe_rel(rel) {
            return None;
        }
        let root = self.dir.canonicalize().ok()?;
        let path = self.dir.join(rel).canonicalize().ok()?;
        if !path.starts_with(&root) {
            return None;
        }
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > READ_FILE_MAX {
            return None;
        }
        std::fs::read(path).ok()
    }

    /// Writes a file of the resource (FiveM's `SaveResourceFile`): a
    /// relative path that stays inside its folder, links included, at most
    /// [`WRITE_FILE_MAX`] bytes. Missing folders on the way are made. The
    /// manifest cannot be written. The file is replaced whole (written
    /// beside it, then renamed), so a crash leaves the old or the new one.
    pub fn write_file(&self, rel: &str, data: &[u8]) -> std::result::Result<(), String> {
        if !safe_rel(rel) {
            return Err("the path must be relative and stay inside the resource".into());
        }
        if data.len() as u64 > WRITE_FILE_MAX {
            return Err(format!("larger than {} MiB", WRITE_FILE_MAX >> 20));
        }
        let path = self.dir.join(rel);
        let root = self.dir.canonicalize().map_err(|e| e.to_string())?;
        if rel.eq_ignore_ascii_case(MANIFEST)
            || path.canonicalize().is_ok_and(|p| p == root.join(MANIFEST))
        {
            return Err(format!("{MANIFEST} cannot be written"));
        }
        let outside = || "the path leaves the resource's folder".to_string();
        // The deepest folder that exists must be inside (a link may point
        // out); the ones after it are made there.
        let parent = path.parent().ok_or_else(outside)?;
        let existing = parent
            .ancestors()
            .find(|a| a.exists())
            .ok_or_else(outside)?;
        if !existing.canonicalize().is_ok_and(|p| p.starts_with(&root)) {
            return Err(outside());
        }
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let parent = parent.canonicalize().map_err(|e| e.to_string())?;
        if !parent.starts_with(&root) {
            return Err(outside());
        }
        let name = path.file_name().ok_or_else(outside)?;
        let target = parent.join(name);
        // A link there is replaced by the file, never written through.
        if std::fs::symlink_metadata(&target).is_ok_and(|m| m.is_dir()) {
            return Err("that is a folder".into());
        }
        let mut tmp_name = name.to_os_string();
        tmp_name.push(".saving");
        let tmp = parent.join(tmp_name);
        std::fs::write(&tmp, data)
            .and_then(|()| std::fs::rename(&tmp, &target))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                e.to_string()
            })
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let invalid = |msg: String| Error::Invalid {
            resource: name.clone(),
            msg,
        };
        if !valid_resource_name(&name) {
            return Err(invalid("names are 1-64 of a-z, 0-9, _ and -".into()));
        }
        let mpath = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&mpath).map_err(|source| Error::Io {
            path: mpath.clone(),
            source,
        })?;
        let manifest: Manifest = toml::from_str(&text).map_err(|e| invalid(e.to_string()))?;
        if manifest.api > API_VERSION {
            return Err(invalid(format!(
                "needs API {}, this server has {API_VERSION}",
                manifest.api
            )));
        }
        for side in [&manifest.server, &manifest.client, &manifest.shared] {
            for f in side.scripts.iter().chain(&side.files) {
                if !safe_rel(f) {
                    return Err(invalid(format!("{f}: paths must stay inside the resource")));
                }
                if !dir.join(f).is_file() {
                    return Err(invalid(format!("{f} does not exist")));
                }
            }
            for s in &side.scripts {
                if language_of(s).is_none() {
                    return Err(invalid(format!("{s}: unknown script language")));
                }
            }
        }
        for (key, server, shared, client) in [
            (
                "ui_page",
                &manifest.server.ui_page,
                &manifest.shared.ui_page,
                &manifest.client.ui_page,
            ),
            (
                "loadscreen",
                &manifest.server.loadscreen,
                &manifest.shared.loadscreen,
                &manifest.client.loadscreen,
            ),
        ] {
            if server.is_some() || shared.is_some() {
                return Err(invalid(format!("{key} belongs in [client]")));
            }
            if let Some(page) = client
                && !manifest.client.files.contains(page)
                && !manifest.shared.files.contains(page)
            {
                return Err(invalid(format!(
                    "{key} {page} must also be listed in files"
                )));
            }
        }
        if manifest.server.loadscreen_manual_shutdown || manifest.shared.loadscreen_manual_shutdown
        {
            return Err(invalid(
                "loadscreen_manual_shutdown belongs in [client]".into(),
            ));
        }
        if manifest.client.loadscreen_manual_shutdown && manifest.client.loadscreen.is_none() {
            return Err(invalid(
                "loadscreen_manual_shutdown needs a loadscreen page".into(),
            ));
        }
        Ok(Self {
            name,
            dir: dir.to_owned(),
            manifest,
        })
    }

    /// Shared scripts first, then the side's own, as FiveM orders them.
    pub fn server_scripts(&self) -> impl Iterator<Item = &String> {
        self.manifest
            .shared
            .scripts
            .iter()
            .chain(&self.manifest.server.scripts)
    }

    /// What a client must download: shared and client scripts and client
    /// files, each with its BLAKE3 hash.
    pub fn client_view(&self) -> Result<ClientResource> {
        let m = &self.manifest;
        let mut files = Vec::new();
        for f in m
            .shared
            .scripts
            .iter()
            .chain(&m.client.scripts)
            .chain(&m.shared.files)
            .chain(&m.client.files)
        {
            let p = self.dir.join(f);
            let bytes = std::fs::read(&p).map_err(|source| Error::Io {
                path: p.clone(),
                source,
            })?;
            files.push(ResourceFile {
                path: f.replace('\\', "/"),
                blake3: *blake3::hash(&bytes).as_bytes(),
                size: bytes.len() as u64,
            });
        }
        Ok(ClientResource {
            name: self.name.clone(),
            version: m.version.clone(),
            files,
            scripts: m
                .shared
                .scripts
                .iter()
                .chain(&m.client.scripts)
                .map(|s| s.replace('\\', "/"))
                .collect(),
            ui_page: m.client.ui_page.as_ref().map(|p| p.replace('\\', "/")),
            loadscreen: m.client.loadscreen.as_ref().map(|p| p.replace('\\', "/")),
            loadscreen_manual_shutdown: m.client.loadscreen_manual_shutdown,
        })
    }
}

/// Every resource under a folder. A folder whose name is in brackets
/// (`[gamemodes]`) is a category and is searched too, as in FiveM.
pub fn scan(root: &Path) -> (BTreeMap<String, Resource>, Vec<Error>) {
    let mut found = BTreeMap::new();
    let mut errors = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            errors.push(Error::Io {
                path: dir.clone(),
                source: std::io::Error::other("cannot read folder"),
            });
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with('[') && n.ends_with(']') {
                stack.push(p);
            } else if p.join(MANIFEST).is_file() {
                match Resource::load(&p) {
                    Ok(r) => {
                        if found.contains_key(&r.name) {
                            errors.push(Error::Invalid {
                                resource: r.name.clone(),
                                msg: "defined twice".into(),
                            });
                        } else {
                            found.insert(r.name.clone(), r);
                        }
                    }
                    Err(err) => errors.push(err),
                }
            }
        }
    }
    (found, errors)
}

/// `wanted` and everything they depend on, dependencies first.
pub fn start_order(all: &BTreeMap<String, Resource>, wanted: &[String]) -> Result<Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit(
        name: &str,
        from: &str,
        all: &BTreeMap<String, Resource>,
        marks: &mut HashMap<String, Mark>,
        out: &mut Vec<String>,
    ) -> Result<()> {
        match marks.get(name) {
            Some(Mark::Done) => return Ok(()),
            Some(Mark::Visiting) => return Err(Error::Cycle(name.to_owned())),
            None => {}
        }
        let r = all.get(name).ok_or_else(|| Error::Invalid {
            resource: from.to_owned(),
            msg: format!("depends on {name}, which does not exist"),
        })?;
        marks.insert(name.to_owned(), Mark::Visiting);
        for d in &r.manifest.dependencies {
            visit(d, name, all, marks, out)?;
        }
        marks.insert(name.to_owned(), Mark::Done);
        out.push(name.to_owned());
        Ok(())
    }
    let mut marks = HashMap::new();
    let mut out = Vec::new();
    for w in wanted {
        visit(w, "server config", all, &mut marks, &mut out)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(root: &Path, name: &str, manifest: &str, files: &[&str]) {
        let d = root.join(name);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(MANIFEST), manifest).unwrap();
        for f in files {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, format!("-- {f}")).unwrap();
        }
    }

    #[test]
    fn scans_categories_orders_dependencies_and_hashes_client_files() {
        let t = tempfile::tempdir().unwrap();
        res(
            t.path(),
            "base",
            "[server]\nscripts=[\"s.lua\"]\n",
            &["s.lua"],
        );
        res(
            &t.path().join("[gamemodes]"),
            "race",
            "version=\"1.2.0\"\ndependencies=[\"base\"]\n[shared]\nscripts=[\"sh.lua\"]\n[client]\nscripts=[\"c.lua\"]\nfiles=[\"ui/i.html\"]\n",
            &["sh.lua", "c.lua", "ui/i.html"],
        );
        let (all, errs) = scan(t.path());
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(
            start_order(&all, &["race".into()]).unwrap(),
            ["base", "race"]
        );
        let cv = all["race"].client_view().unwrap();
        assert_eq!(cv.version, "1.2.0");
        let paths: Vec<_> = cv.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["sh.lua", "c.lua", "ui/i.html"]);
        assert_eq!(cv.files[0].blake3, *blake3::hash(b"-- sh.lua").as_bytes());
    }

    #[test]
    fn read_file_stays_inside_the_resource() {
        let t = tempfile::tempdir().unwrap();
        res(
            t.path(),
            "data",
            "[server]
scripts=[\"s.lua\"]
",
            &["s.lua", "cfg/a.json"],
        );
        std::fs::write(t.path().join("secret.txt"), "no").unwrap();
        let (all, errs) = scan(t.path());
        assert!(errs.is_empty(), "{errs:?}");
        let r = &all["data"];
        assert_eq!(
            r.read_file("cfg/a.json").as_deref(),
            Some(&b"-- cfg/a.json"[..])
        );
        for bad in [
            "../secret.txt",
            "/etc/passwd",
            "cfg",
            "missing.txt",
            "",
            "cfg/../../secret.txt",
        ] {
            assert_eq!(r.read_file(bad), None, "{bad}");
        }
    }

    #[test]
    fn write_file_stays_inside_the_resource() {
        let t = tempfile::tempdir().unwrap();
        res(
            t.path(),
            "data",
            "[server]
scripts=[\"s.lua\"]
",
            &["s.lua"],
        );
        let (all, errs) = scan(t.path());
        assert!(errs.is_empty(), "{errs:?}");
        let r = &all["data"];
        r.write_file("saves/one/a.json", b"{}").unwrap();
        assert_eq!(r.read_file("saves/one/a.json").as_deref(), Some(&b"{}"[..]));
        r.write_file("saves/one/a.json", b"[1]").unwrap();
        assert_eq!(
            r.read_file("saves/one/a.json").as_deref(),
            Some(&b"[1]"[..])
        );
        for bad in [
            "../escape.txt",
            "/abs.txt",
            "",
            "saves/../../escape.txt",
            "resource.toml",
            "saves",
        ] {
            assert!(r.write_file(bad, b"x").is_err(), "{bad}");
        }
        assert!(!t.path().join("escape.txt").exists());
        let big = vec![0u8; WRITE_FILE_MAX as usize + 1];
        assert!(r.write_file("big.bin", &big).is_err());
        // No temporary file is left behind.
        let left: Vec<_> = std::fs::read_dir(r.dir.join("saves/one"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["a.json"]);
    }

    #[test]
    fn the_example_resources_are_valid() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/resources");
        let (all, errs) = scan(&dir);
        assert!(errs.is_empty(), "{errs:?}");
        assert!(all.contains_key("loadscreen") && all.contains_key("spawn"));
        for r in all.values() {
            r.client_view().unwrap();
        }
    }

    #[test]
    fn manual_loadscreen_shutdown_needs_a_client_loadscreen() {
        let t = tempfile::tempdir().unwrap();
        res(
            t.path(),
            "ls",
            "[client]\nfiles=[\"i.html\"]\nloadscreen=\"i.html\"\nloadscreen_manual_shutdown=true\n",
            &["i.html"],
        );
        res(
            t.path(),
            "nopage",
            "[client]\nloadscreen_manual_shutdown=true\n",
            &[],
        );
        res(
            t.path(),
            "server",
            "[server]\nloadscreen_manual_shutdown=true\n",
            &[],
        );
        let (all, errs) = scan(t.path());
        assert_eq!(errs.len(), 2, "{errs:?}");
        let cv = all["ls"].client_view().unwrap();
        assert!(cv.loadscreen_manual_shutdown);
        assert_eq!(cv.loadscreen.as_deref(), Some("i.html"));
    }

    #[test]
    fn metadata_holds_one_string_or_a_list() {
        let m: Manifest = toml::from_str(
            "[metadata]
map = \"leonida\"
spawnpoint = [\"1,2,3\", \"4,5,6\"]
",
        )
        .unwrap();
        assert_eq!(m.metadata["map"].values(), ["leonida"]);
        assert_eq!(m.metadata["spawnpoint"].values(), ["1,2,3", "4,5,6"]);
        assert!(
            toml::from_str::<Manifest>(
                "[metadata]
n = 3
"
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_escaping_paths_missing_files_and_bad_names() {
        let t = tempfile::tempdir().unwrap();
        res(
            t.path(),
            "evil",
            "[client]\nfiles=[\"../../secret.txt\"]\n",
            &[],
        );
        res(
            t.path(),
            "missing",
            "[server]\nscripts=[\"nope.lua\"]\n",
            &[],
        );
        res(t.path(), "Bad Name", "", &[]);
        res(
            t.path(),
            "weird",
            "[server]\nscripts=[\"x.py\"]\n",
            &["x.py"],
        );
        res(t.path(), "typo", "dependancies=[]\n", &[]);
        let (all, errs) = scan(t.path());
        assert!(all.is_empty());
        assert_eq!(errs.len(), 5, "{errs:?}");
    }

    #[test]
    fn cycles_and_missing_dependencies_are_errors() {
        let t = tempfile::tempdir().unwrap();
        res(t.path(), "a", "dependencies=[\"b\"]\n", &[]);
        res(t.path(), "b", "dependencies=[\"a\"]\n", &[]);
        res(t.path(), "c", "dependencies=[\"zzz\"]\n", &[]);
        let (all, _) = scan(t.path());
        assert!(matches!(
            start_order(&all, &["a".into()]),
            Err(Error::Cycle(_))
        ));
        assert!(matches!(
            start_order(&all, &["c".into()]),
            Err(Error::Invalid { .. })
        ));
    }
}
