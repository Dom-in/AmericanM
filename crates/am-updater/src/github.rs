//! The parts of GitHub's REST API the updater reads. Unauthenticated
//! requests are limited to 60 an hour, so callers should check on demand
//! or at launcher start, not in a loop. `GITHUB_TOKEN`, if set, is sent
//! (and never logged) to raise that limit.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, USER_AGENT};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    #[serde(rename = "browser_download_url")]
    pub url: String,
    /// `sha256:<hex>`, published by GitHub for assets uploaded since 2025.
    #[serde(default)]
    pub digest: Option<String>,
}

impl Asset {
    pub fn sha256(&self) -> Option<&str> {
        self.digest
            .as_deref()
            .and_then(|d| d.strip_prefix("sha256:"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
    /// RFC 3339; sorts correctly as text.
    pub published_at: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    pub assets: Vec<Asset>,
    pub html_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub date: String,
    pub summary: String,
}

fn get(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    let mut req = ureq::get(url)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Some(token) = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty()) {
        req = req.header("Authorization", &format!("Bearer {token}"));
    }
    req.call().map_err(|e| Error::Http(e.to_string()))
}

fn get_json<T: serde::de::DeserializeOwned>(url: &str) -> Result<T> {
    let mut resp = get(url)?;
    let text = resp
        .body_mut()
        .with_config()
        .limit(16 << 20)
        .read_to_string()
        .map_err(|e| Error::Http(e.to_string()))?;
    serde_json::from_str(&text).map_err(|e| Error::BadResponse {
        url: url.to_owned(),
        msg: e.to_string(),
    })
}

/// Published releases, newest first (GitHub's order). Drafts are dropped.
pub fn releases(owner: &str, repo: &str, per_page: u32) -> Result<Vec<Release>> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page={per_page}");
    let mut list: Vec<Release> = get_json(&url)?;
    list.retain(|r| !r.draft);
    Ok(list)
}

/// The newest commit on `branch`.
pub fn head_commit(owner: &str, repo: &str, branch: &str) -> Result<Commit> {
    #[derive(Deserialize)]
    struct Raw {
        sha: String,
        commit: RawCommit,
    }
    #[derive(Deserialize)]
    struct RawCommit {
        message: String,
        committer: RawWho,
    }
    #[derive(Deserialize)]
    struct RawWho {
        date: String,
    }
    let url = format!("https://api.github.com/repos/{owner}/{repo}/commits/{branch}");
    let raw: Raw = get_json(&url)?;
    Ok(Commit {
        sha: raw.sha,
        date: raw.commit.committer.date,
        summary: raw
            .commit
            .message
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned(),
    })
}

/// Downloads `url` into `out`, returning the response for streaming.
pub(crate) fn open_download(url: &str) -> Result<ureq::http::Response<ureq::Body>> {
    // Release assets redirect to a CDN; no API token is sent there.
    ureq::get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| Error::Http(e.to_string()))
}

/// A small file (at most `limit` bytes), such as a release's manifest.
pub(crate) fn download_small(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut resp = open_download(url)?;
    resp.body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| Error::Http(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_release_listing() {
        let json = r#"[{"tag_name":"amd-4.6","name":"larp-amd-4.6","prerelease":false,"draft":false,
            "published_at":"2026-12-07T19:55:07Z","html_url":"https://example/r",
            "assets":[{"name":"larp-amd-4.6.zip","size":127010396,
              "browser_download_url":"https://example/a.zip",
              "digest":"sha256:a8f9c2b57d41147a440cc2aa4217c815f78dd9d48d56d27da0259304f5351a1b"}]},
            {"tag_name":"draft","prerelease":false,"draft":true,"published_at":null,"html_url":"x","assets":[]}]"#;
        let mut list: Vec<Release> = serde_json::from_str(json).unwrap();
        list.retain(|r| !r.draft);
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].assets[0].sha256(),
            Some("a8f9c2b57d41147a440cc2aa4217c815f78dd9d48d56d27da0259304f5351a1b")
        );
    }

    /// Talks to GitHub; run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn live_upstreams_answer() {
        let (o, r) = ("larpcity", "larp");
        let list = releases(o, r, 5).unwrap();
        assert!(!list.is_empty(), "{o}/{r}");
        eprintln!("{o}/{r}: {} ({:?})", list[0].tag_name, list[0].published_at);
        eprintln!("{:?}", head_commit(o, r, "main").unwrap());
    }
}
