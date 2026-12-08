//! Verified downloads.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::github::Asset;
use crate::{Error, Result, io_err};

/// Streams `reader` into `out`, hashing as it goes; the file only gets its
/// final name once size and hash match. Returns the SHA-256 hex.
pub fn save_verified(
    mut reader: impl Read,
    out: &Path,
    name: &str,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    mut progress: impl FnMut(u64),
) -> Result<String> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let part = PathBuf::from(format!("{}.part", out.display()));
    let mut file = std::fs::File::create(&part).map_err(io_err(&part))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 << 10];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(io_err(&part))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(io_err(&part))?;
        total += n as u64;
        if expected_size.is_some_and(|s| total > s) {
            drop(file);
            let _ = std::fs::remove_file(&part);
            return Err(Error::Verification {
                name: name.into(),
                msg: "larger than announced".into(),
            });
        }
        progress(total);
    }
    file.sync_all().map_err(io_err(&part))?;
    drop(file);
    let sha = hex::encode(hasher.finalize());
    let fail = |msg: String| {
        let _ = std::fs::remove_file(&part);
        Err(Error::Verification {
            name: name.into(),
            msg,
        })
    };
    if let Some(s) = expected_size
        && s != total
    {
        return fail(format!("{total} bytes, expected {s}"));
    }
    if let Some(h) = expected_sha256
        && !h.eq_ignore_ascii_case(&sha)
    {
        return fail(format!("sha256 {sha}, expected {h}"));
    }
    std::fs::rename(&part, out).map_err(io_err(out))?;
    Ok(sha)
}

/// Downloads a release asset into `dir`. An asset without a published
/// digest is refused unless `allow_unhashed`: size alone does not prove
/// integrity.
pub fn fetch_asset(
    asset: &Asset,
    dir: &Path,
    allow_unhashed: bool,
    progress: impl FnMut(u64),
) -> Result<(PathBuf, String)> {
    let sha = asset.sha256();
    if sha.is_none() && !allow_unhashed {
        return Err(Error::Verification {
            name: asset.name.clone(),
            msg: "upstream published no SHA-256 for this asset".into(),
        });
    }
    let out = dir.join(&asset.name);
    if let Some(sha) = sha
        && out.is_file()
        && file_sha256(&out).is_ok_and(|have| have.eq_ignore_ascii_case(sha))
    {
        return Ok((out, sha.to_ascii_lowercase()));
    }
    let resp = crate::github::open_download(&asset.url)?;
    let reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
    let got = save_verified(reader, &out, &asset.name, Some(asset.size), sha, progress)?;
    Ok((out, got))
}

pub fn file_sha256(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path).map_err(io_err(path))?;
    let mut h = Sha256::new();
    std::io::copy(&mut f, &mut h).map_err(io_err(path))?;
    Ok(hex::encode(h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC_SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn accepts_matching_and_rejects_tampered_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a.zip");
        let sha =
            save_verified(&b"abc"[..], &out, "a.zip", Some(3), Some(ABC_SHA), |_| {}).unwrap();
        assert_eq!(sha, ABC_SHA);
        assert_eq!(std::fs::read(&out).unwrap(), b"abc");

        let bad = dir.path().join("b.zip");
        assert!(save_verified(&b"abd"[..], &bad, "b.zip", Some(3), Some(ABC_SHA), |_| {}).is_err());
        assert!(!bad.exists() && !dir.path().join("b.zip.part").exists());
        assert!(save_verified(&b"abcd"[..], &bad, "b.zip", Some(3), None, |_| {}).is_err());
    }

    #[test]
    fn unhashed_assets_are_refused_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let asset = Asset {
            name: "x.zip".into(),
            size: 1,
            url: "http://127.0.0.1:9/x".into(),
            digest: None,
        };
        assert!(matches!(
            fetch_asset(&asset, dir.path(), false, |_| {}),
            Err(Error::Verification { .. })
        ));
    }
}
