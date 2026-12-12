//! AmericanM's own updates: a release of this repository carries a package
//! (a zip of the launcher, the server, the client DLL and the .NET runtime)
//! and a manifest naming it, signed with AmericanM's release key.
//!
//! The launcher trusts nothing GitHub says about the package: the manifest
//! must verify against one of [`RELEASE_KEYS`] (compiled in), and the
//! package must have the manifest's size and SHA-256. Only a newer version
//! than the running one is offered, so an old signed manifest cannot take
//! an install back.
//!
//! Installing swaps the package's files into the launcher's folder. A file
//! being replaced is renamed `<name>.old` first (Windows lets a running
//! program or loaded DLL be renamed, not overwritten); a failed swap puts
//! every file back. The `.old` files go the next time the launcher starts
//! ([`remove_old_files`]). Files the package does not have are left alone.

use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::{Error, Result, io_err};

/// What the manifest says it is for.
pub const PRODUCT: &str = "americanm";
/// The release assets the launcher reads.
pub const MANIFEST_ASSET: &str = "americanm-manifest.json";
pub const SIGNATURE_ASSET: &str = "americanm-manifest.json.sig";
/// The repository releases come from.
pub const OWNER: &str = "Dom-in";
pub const REPO: &str = "AmericanM";

/// The public keys (hex) a release manifest may be signed with. A new key
/// is added here in a release signed with the old one, so installs follow
/// a key change.
pub const RELEASE_KEYS: &[&str] = &[
    // 2026-12-12: the first key; its secret is the repository secret
    // AMERICANM_RELEASE_KEY.
    "70fe4720e36c92fc7c981bf001768bc9b80e0c176cde169525e0393169cae62e",
];

/// What a signature covers: this, then the manifest's bytes, so a
/// signature made for anything else never verifies as a manifest's.
const SIGNED_PREFIX: &[u8] = b"americanm-release-manifest-v1\n";

/// The most a manifest or its signature may be.
const SMALL_MAX: u64 = 64 << 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    /// The release asset's name.
    pub name: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub product: String,
    /// `major.minor.patch`.
    pub version: String,
    /// The release's tag.
    pub tag: String,
    pub package: Package,
}

/// A newer version, verified and ready to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub manifest: Manifest,
    /// Where the package downloads from (the release's asset).
    pub url: String,
    /// The release's page.
    pub page: String,
    /// The release notes.
    pub notes: String,
}

/// `major.minor.patch`, with or without a leading `v`; nothing else (no
/// pre-release or build suffix: releases are plain versions).
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut parts = v.split('.');
    let mut next = || -> Option<u64> {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// A new release key: (secret, public), both hex. The secret signs
/// manifests ([`sign`]) and must never be published.
pub fn generate_key() -> (String, String) {
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    (
        hex::encode(key.to_bytes()),
        hex::encode(key.verifying_key().to_bytes()),
    )
}

fn secret(secret_hex: &str) -> Result<SigningKey> {
    let bytes: [u8; 32] = hex::decode(secret_hex.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| Error::State("a release key is 64 hex digits".into()))?;
    Ok(SigningKey::from_bytes(&bytes))
}

/// The public key (hex) of a secret one.
pub fn public_key(secret_hex: &str) -> Result<String> {
    Ok(hex::encode(secret(secret_hex)?.verifying_key().to_bytes()))
}

fn signed(manifest: &[u8]) -> Vec<u8> {
    [SIGNED_PREFIX, manifest].concat()
}

/// Signs a manifest's bytes: the signature as hex, for the `.sig` asset.
pub fn sign(manifest: &[u8], secret_hex: &str) -> Result<String> {
    Ok(hex::encode(
        secret(secret_hex)?.sign(&signed(manifest)).to_bytes(),
    ))
}

/// The manifest, if `signature` (hex) is one of `keys`' over its bytes and
/// it is AmericanM's. Nothing in an unverified manifest is read.
pub fn verify(manifest: &[u8], signature: &str, keys: &[&str]) -> Result<Manifest> {
    let bad = |msg: &str| Error::Verification {
        name: MANIFEST_ASSET.into(),
        msg: msg.into(),
    };
    let sig: [u8; 64] = hex::decode(signature.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| bad("the signature is not 128 hex digits"))?;
    let sig = Signature::from_bytes(&sig);
    let message = signed(manifest);
    let trusted = keys.iter().any(|k| {
        hex::decode(k)
            .ok()
            .and_then(|b| <[u8; 32]>::try_from(b).ok())
            .and_then(|b| VerifyingKey::from_bytes(&b).ok())
            .is_some_and(|vk| vk.verify_strict(&message, &sig).is_ok())
    });
    if !trusted {
        return Err(bad("not signed with an AmericanM release key"));
    }
    let m: Manifest =
        serde_json::from_slice(manifest).map_err(|e| bad(&format!("not a manifest: {e}")))?;
    if m.product != PRODUCT {
        return Err(bad("a manifest for something else"));
    }
    if parse_version(&m.version).is_none() {
        return Err(bad("its version is not major.minor.patch"));
    }
    let hex_sha = m.package.sha256.len() == 64
        && m.package
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    let plain_name = !m.package.name.is_empty()
        && !m.package.name.contains(['/', '\\'])
        && m.package.name.ends_with(".zip");
    if !hex_sha || !plain_name || m.package.size == 0 {
        return Err(bad("its package is not named, sized and hashed"));
    }
    Ok(m)
}

/// Whether `m` is newer than the running `current` version.
pub fn is_newer(m: &Manifest, current: &str) -> bool {
    match (parse_version(&m.version), parse_version(current)) {
        (Some(new), Some(now)) => new > now,
        _ => false,
    }
}

/// The newest release with a manifest that verifies, if it is newer than
/// `current` (pre-releases are skipped). Releases without a manifest, or
/// with one that does not verify, are passed over: a bad upload is never
/// offered, and an older good release behind it is not offered either.
pub fn check(current: &str, keys: &[&str]) -> Result<Option<Update>> {
    if keys.is_empty() {
        return Err(Error::State(
            "this build has no release key: updates are off (build from source to update)".into(),
        ));
    }
    let releases = crate::github::releases(OWNER, REPO, 10)?;
    for r in releases.iter().filter(|r| !r.prerelease) {
        let asset = |name: &str| r.assets.iter().find(|a| a.name == name);
        let (Some(m), Some(s)) = (asset(MANIFEST_ASSET), asset(SIGNATURE_ASSET)) else {
            continue;
        };
        let manifest = crate::github::download_small(&m.url, SMALL_MAX)?;
        let sig = crate::github::download_small(&s.url, SMALL_MAX)?;
        let Ok(manifest) = verify(&manifest, &String::from_utf8_lossy(&sig), keys) else {
            continue;
        };
        if manifest.tag != r.tag_name {
            continue;
        }
        let Some(package) = asset(&manifest.package.name) else {
            continue;
        };
        if !is_newer(&manifest, current) {
            return Ok(None);
        }
        return Ok(Some(Update {
            url: package.url.clone(),
            page: r.html_url.clone(),
            notes: r.body.clone().unwrap_or_default(),
            manifest,
        }));
    }
    Ok(None)
}

/// Where downloads and the unpacked package wait (in the launcher's
/// folder, so the swap is a rename on one drive).
fn work_dir(dir: &Path) -> PathBuf {
    dir.join(".update")
}

/// Downloads `update`'s package, checks it against the manifest and swaps
/// it into `dir` (the launcher's folder). Returns the files replaced or
/// added, relative to `dir`.
pub fn install(update: &Update, dir: &Path, progress: impl FnMut(u64)) -> Result<Vec<PathBuf>> {
    let work = work_dir(dir);
    let p = &update.manifest.package;
    let zip = work.join(&p.name);
    let have = zip.is_file()
        && crate::download::file_sha256(&zip).is_ok_and(|h| h.eq_ignore_ascii_case(&p.sha256));
    if !have {
        let resp = crate::github::open_download(&update.url)?;
        let reader = resp.into_body().into_with_config().limit(p.size).reader();
        crate::download::save_verified(
            reader,
            &zip,
            &p.name,
            Some(p.size),
            Some(&p.sha256),
            progress,
        )?;
    }
    install_zip(&zip, dir)
}

/// Unpacks a verified package and swaps it into `dir`.
pub fn install_zip(zip: &Path, dir: &Path) -> Result<Vec<PathBuf>> {
    let staging = work_dir(dir).join("staging");
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(io_err(&staging))?;
    }
    crate::store::extract(zip, &staging)?;
    let swapped = swap_in(&staging, dir);
    let _ = std::fs::remove_dir_all(&staging);
    swapped
}

/// `file` with `.old` added to its name.
fn old_name(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".old");
    PathBuf::from(s)
}

/// Every file under `dir`, relative to it.
fn files_under(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(io_err(&d))? {
            let e = e.map_err(io_err(&d))?;
            let path = e.path();
            let kind = e.file_type().map_err(io_err(&path))?;
            if kind.is_dir() {
                todo.push(path);
            } else if kind.is_file()
                && let Ok(rel) = path.strip_prefix(dir)
            {
                out.push(rel.to_path_buf());
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Moves every file of `staging` into `dir`, the files it replaces kept as
/// `.old`. All or nothing: on a failure, what was moved goes back.
pub fn swap_in(staging: &Path, dir: &Path) -> Result<Vec<PathBuf>> {
    let files = files_under(staging)?;
    if files.is_empty() {
        return Err(Error::Archive("the package is empty".into()));
    }
    // (target, whether it was there before) for each file moved in.
    let mut done: Vec<(PathBuf, bool)> = Vec::new();
    let undo = |done: &[(PathBuf, bool)]| {
        for (target, had) in done.iter().rev() {
            let _ = std::fs::remove_file(target);
            if *had {
                let _ = std::fs::rename(old_name(target), target);
            }
        }
    };
    for rel in &files {
        let from = staging.join(rel);
        let target = dir.join(rel);
        let step = || -> Result<bool> {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(io_err(parent))?;
            }
            let had = target.exists();
            if had {
                let old = old_name(&target);
                if old.exists() {
                    std::fs::remove_file(&old).map_err(io_err(&old))?;
                }
                std::fs::rename(&target, &old).map_err(io_err(&target))?;
            }
            if let Err(e) = std::fs::rename(&from, &target) {
                if had {
                    let _ = std::fs::rename(old_name(&target), &target);
                }
                return Err(io_err(&target)(e));
            }
            Ok(had)
        };
        match step() {
            Ok(had) => done.push((target, had)),
            Err(e) => {
                undo(&done);
                return Err(e);
            }
        }
    }
    Ok(files)
}

/// Removes the `.old` files an update left in `dir` (the launcher's
/// folder), and the update's leftovers; files still in use stay for next
/// time. Returns how many went.
pub fn remove_old_files(dir: &Path) -> usize {
    let Ok(files) = files_under(dir) else {
        return 0;
    };
    let mut n = 0;
    for rel in files {
        let top_is_work = rel
            .components()
            .next()
            .is_some_and(|c| c.as_os_str() == ".update");
        // Only what an update made: `x.old` beside the `x` that replaced it.
        let replaced = rel.extension().is_some_and(|e| e == "old")
            && dir.join(rel.with_extension("")).is_file();
        if !top_is_work && replaced && std::fs::remove_file(dir.join(&rel)).is_ok() {
            n += 1;
        }
    }
    let staging = work_dir(dir).join("staging");
    if staging.exists() {
        let _ = std::fs::remove_dir_all(staging);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn manifest_json(version: &str) -> Vec<u8> {
        serde_json::to_vec(&Manifest {
            product: PRODUCT.into(),
            version: version.into(),
            tag: format!("v{version}"),
            package: Package {
                name: format!("americanm-{version}-windows-x64.zip"),
                size: 10,
                sha256: "ab".repeat(32),
            },
        })
        .unwrap()
    }

    #[test]
    fn versions_are_plain_and_compare_as_numbers() {
        assert_eq!(parse_version("v0.10.2"), Some((0, 10, 2)));
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        for bad in [
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-rc1",
            "",
            "v",
            "1..3",
            "+1.2.3",
        ] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
        let m = |v: &str| serde_json::from_slice::<Manifest>(&manifest_json(v)).unwrap();
        assert!(is_newer(&m("0.10.0"), "0.9.9"));
        assert!(!is_newer(&m("0.1.0"), "0.1.0"));
        assert!(!is_newer(&m("0.0.9"), "0.1.0"), "never back");
        assert!(!is_newer(&m("1.0.0"), "dev"));
    }

    #[test]
    fn only_a_release_key_signature_verifies() {
        let (secret, public) = generate_key();
        assert_eq!(public_key(&secret).unwrap(), public);
        let (_, other) = generate_key();
        let json = manifest_json("0.2.0");
        let sig = sign(&json, &secret).unwrap();
        let m = verify(&json, &sig, &[&other, &public]).unwrap();
        assert_eq!((m.version.as_str(), m.tag.as_str()), ("0.2.0", "v0.2.0"));
        // A newline after the hex (as a file has) is fine.
        assert!(verify(&json, &format!("{sig}\n"), &[&public]).is_ok());

        assert!(verify(&json, &sig, &[&other]).is_err(), "unknown key");
        assert!(verify(&json, &sig, &[]).is_err(), "no keys");
        let mut changed = json.clone();
        changed[5] ^= 1;
        assert!(
            verify(&changed, &sig, &[&public]).is_err(),
            "changed manifest"
        );
        assert!(verify(&json, "00", &[&public]).is_err(), "short signature");
        // A signature over the bare bytes (no prefix) is not a manifest's.
        let bare = hex::encode(secret_key(&secret).sign(&json).to_bytes());
        assert!(verify(&json, &bare, &[&public]).is_err());
    }

    fn secret_key(hex_secret: &str) -> SigningKey {
        secret(hex_secret).unwrap()
    }

    #[test]
    fn signed_manifests_must_still_make_sense() {
        let (secret, public) = generate_key();
        let check = |m: serde_json::Value| {
            let bytes = serde_json::to_vec(&m).unwrap();
            verify(&bytes, &sign(&bytes, &secret).unwrap(), &[&public])
        };
        let good = serde_json::json!({
            "product": "americanm", "version": "0.2.0", "tag": "v0.2.0",
            "package": { "name": "a.zip", "size": 3, "sha256": "ab".repeat(32) }
        });
        assert!(check(good.clone()).is_ok());
        for (path, v) in [
            ("/product", serde_json::json!("other")),
            ("/version", serde_json::json!("0.2")),
            ("/package/name", serde_json::json!("../a.zip")),
            ("/package/name", serde_json::json!("a.exe")),
            ("/package/size", serde_json::json!(0)),
            ("/package/sha256", serde_json::json!("AB".repeat(32))),
            ("/package/sha256", serde_json::json!("ab")),
        ] {
            let mut m = good.clone();
            *m.pointer_mut(path).unwrap() = v;
            assert!(check(m).is_err(), "{path}");
        }
    }

    #[test]
    fn the_release_keys_are_public_keys() {
        assert!(!RELEASE_KEYS.is_empty());
        for k in RELEASE_KEYS {
            let bytes: [u8; 32] = hex::decode(k).unwrap().try_into().unwrap();
            assert!(VerifyingKey::from_bytes(&bytes).is_ok(), "{k}");
            assert_eq!(*k, k.to_ascii_lowercase());
        }
    }

    #[test]
    fn checking_without_a_key_says_updates_are_off() {
        assert!(matches!(check("0.1.0", &[]), Err(Error::State(_))));
    }

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let f = std::fs::File::create(path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        for (name, bytes) in files {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(bytes).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn a_package_swaps_in_and_the_old_files_go_later() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("americanm.exe"), "old exe").unwrap();
        std::fs::write(d.join("americanm.toml"), "mine").unwrap();
        let zip = d.join("p.zip");
        zip_of(
            &zip,
            &[
                ("americanm.exe", b"new exe"),
                ("dotnet/AmericanM.Runtime.dll", b"rt"),
            ],
        );
        let files = install_zip(&zip, d).unwrap();
        assert_eq!(
            files,
            [
                PathBuf::from("americanm.exe"),
                Path::new("dotnet").join("AmericanM.Runtime.dll")
            ]
        );
        assert_eq!(std::fs::read(d.join("americanm.exe")).unwrap(), b"new exe");
        assert_eq!(
            std::fs::read(d.join("americanm.exe.old")).unwrap(),
            b"old exe"
        );
        assert_eq!(
            std::fs::read(d.join("dotnet/AmericanM.Runtime.dll")).unwrap(),
            b"rt"
        );
        assert_eq!(std::fs::read(d.join("americanm.toml")).unwrap(), b"mine");
        assert!(!d.join(".update/staging").exists());
        // A second update over the first: the older .old makes way.
        zip_of(&zip, &[("americanm.exe", b"newer")]);
        install_zip(&zip, d).unwrap();
        assert_eq!(
            std::fs::read(d.join("americanm.exe.old")).unwrap(),
            b"new exe"
        );
        // A player's own `.old` file, with nothing beside it, stays.
        std::fs::write(d.join("notes.txt.old"), "mine").unwrap();
        assert_eq!(remove_old_files(d), 1);
        assert!(d.join("notes.txt.old").exists());
        assert!(!d.join("americanm.exe.old").exists());
        assert_eq!(std::fs::read(d.join("americanm.exe")).unwrap(), b"newer");
    }

    #[test]
    fn a_failed_swap_puts_everything_back() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("app");
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::create_dir_all(staging.join("b")).unwrap();
        std::fs::write(d.join("a.exe"), "old a").unwrap();
        std::fs::write(staging.join("a.exe"), "new a").unwrap();
        std::fs::write(staging.join("b").join("c.dll"), "new c").unwrap();
        // `b` is a file where the package needs a folder: the second move
        // fails after the first succeeded.
        std::fs::write(d.join("b"), "in the way").unwrap();
        assert!(swap_in(&staging, &d).is_err());
        assert_eq!(std::fs::read(d.join("a.exe")).unwrap(), b"old a");
        assert!(!d.join("a.exe.old").exists());
        assert_eq!(std::fs::read(d.join("b")).unwrap(), b"in the way");
    }

    #[test]
    fn a_package_that_escapes_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().join("app");
        std::fs::create_dir_all(&d).unwrap();
        let zip = dir.path().join("p.zip");
        zip_of(&zip, &[("../outside.exe", b"x")]);
        assert!(install_zip(&zip, &d).is_err());
        assert!(!dir.path().join("outside.exe").exists());
    }
}
