//! Making AmericanM releases (the release workflow runs this):
//!
//! ```text
//! americanm-release keygen                       a new release key (secret, then public)
//! americanm-release manifest <zip> <version>     writes americanm-manifest.json beside the zip
//! americanm-release sign <manifest>              writes <manifest>.sig, with the secret key
//!                                                from AMERICANM_RELEASE_KEY
//! ```
//!
//! `sign` refuses a key whose public half is not in `RELEASE_KEYS`: the
//! launchers out there would not trust what it signs.

use std::path::Path;
use std::process::ExitCode;

use am_updater::selfupdate::{self, MANIFEST_ASSET, Manifest, PRODUCT, Package};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.as_slice() {
        ["keygen"] => {
            let (secret, public) = selfupdate::generate_key();
            println!("secret {secret}");
            println!("public {public}");
            Ok(())
        }
        ["manifest", zip, version] => manifest(Path::new(zip), version),
        ["sign", manifest] => sign(Path::new(manifest)),
        _ => Err(
            "usage: americanm-release keygen | manifest <zip> <version> | sign <manifest>".into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("americanm-release: {e}");
            ExitCode::FAILURE
        }
    }
}

fn manifest(zip: &Path, version: &str) -> Result<(), String> {
    let version = version.strip_prefix('v').unwrap_or(version);
    if selfupdate::parse_version(version).is_none() {
        return Err(format!("{version}: a version is major.minor.patch"));
    }
    let name = zip
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the package needs a file name")?
        .to_owned();
    let size = std::fs::metadata(zip)
        .map_err(|e| format!("{}: {e}", zip.display()))?
        .len();
    let sha256 = am_updater::download::file_sha256(zip).map_err(|e| e.to_string())?;
    let m = Manifest {
        product: PRODUCT.into(),
        version: version.into(),
        tag: format!("v{version}"),
        package: Package { name, size, sha256 },
    };
    let json = serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?;
    let out = zip.with_file_name(MANIFEST_ASSET);
    std::fs::write(&out, format!("{json}\n")).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("{json}");
    Ok(())
}

fn sign(manifest: &Path) -> Result<(), String> {
    let secret =
        std::env::var("AMERICANM_RELEASE_KEY").map_err(|_| "AMERICANM_RELEASE_KEY is not set")?;
    let public = selfupdate::public_key(&secret).map_err(|e| e.to_string())?;
    if !selfupdate::RELEASE_KEYS.contains(&public.as_str()) {
        return Err(format!(
            "key {public} is not in RELEASE_KEYS: launchers would not trust it"
        ));
    }
    let bytes = std::fs::read(manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
    let sig = selfupdate::sign(&bytes, &secret).map_err(|e| e.to_string())?;
    // What the launchers will do, before anything is published.
    selfupdate::verify(&bytes, &sig, selfupdate::RELEASE_KEYS).map_err(|e| e.to_string())?;
    let mut out = manifest.as_os_str().to_owned();
    out.push(".sig");
    std::fs::write(&out, format!("{sig}\n")).map_err(|e| format!("{e}"))?;
    println!("signed with {public}");
    Ok(())
}
