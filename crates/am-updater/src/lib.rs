//! Keeping upstream software current without breaking a working install.
//!
//! * [`github`]: releases and the newest commit of an upstream repository.
//! * [`download`]: a release asset fetched to disk, its size and SHA-256
//!   checked against what GitHub publishes before anything uses it.
//! * [`selfupdate`]: AmericanM's own releases: a signed manifest, the
//!   package it names, and the swap into the launcher's folder.
//! * [`store`]: versioned installs. Each version is extracted into its own
//!   folder through a staging folder, so a failed install never touches
//!   the current one; the previous versions stay for rollback.

pub mod download;
pub mod github;
pub mod selfupdate;
pub mod store;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("network: {0}")]
    Http(String),
    #[error("unexpected response from {url}: {msg}")]
    BadResponse { url: String, msg: String },
    #[error("{path}: {source}")]
    Io {
        path: std::path::PathBuf,
        source: std::io::Error,
    },
    #[error("download of {name} failed verification: {msg}")]
    Verification { name: String, msg: String },
    #[error("archive: {0}")]
    Archive(String),
    #[error("{0}")]
    State(String),
    #[error(transparent)]
    Shared(#[from] am_shared::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn io_err(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Error + '_ {
    move |source| Error::Io {
        path: path.to_owned(),
        source,
    }
}

/// A generic client name; no user details go to upstream services.
pub const USER_AGENT: &str = concat!("AmericanM-updater/", env!("CARGO_PKG_VERSION"));
