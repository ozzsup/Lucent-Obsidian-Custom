//! Manual, read-only upstream release comparison. No executable downloads or installation.

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

/// The manifest: an asset of the latest GitHub release.
pub const FEED: &str = "https://github.com/Ayoub-Yone/Lucent-Obsidian/releases/latest/download/latest.json";
/// The manifest's platform entry.
const PLATFORM: &str = "windows-x86_64";

/// One release, as the manifest describes it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub pub_date: String,
    pub url: String,
    /// Base64 of the minisign `.sig` file (the Tauri updater's format).
    pub signature: String,
    /// Lower-case hex.
    pub sha256: String,
}

/// Where the manifest is read: `LUCENT_UPDATE_FEED` (a URL or a local file, for dry runs) or `FEED`.
pub fn feed() -> String {
    std::env::var("LUCENT_UPDATE_FEED").ok().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| FEED.to_string())
}

/// `latest.json` -> the Windows release. Pure.
pub fn parse(manifest: &str) -> Result<Release, String> {
    let v: Value = serde_json::from_str(manifest).map_err(|e| format!("manifest: {e}"))?;
    let p = &v["platforms"][PLATFORM];
    let text = |x: &Value| x.as_str().unwrap_or_default().trim().to_string();
    let r = Release {
        version: text(&v["version"]).trim_start_matches('v').to_string(),
        notes: text(&v["notes"]),
        pub_date: text(&v["pub_date"]),
        url: text(&p["url"]),
        signature: text(&p["signature"]),
        sha256: text(&p["sha256"]).to_ascii_lowercase(),
    };
    if r.version.is_empty() || r.url.is_empty() || r.signature.is_empty() || r.sha256.len() != 64 || !r.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("manifest: no complete {PLATFORM} entry (version, url, signature, sha256)"));
    }
    Ok(r)
}

/// `major.minor.patch[-pre]` as comparable parts; a pre-release sorts before its release. Pure.
fn key(v: &str) -> Option<(u64, u64, u64, bool, String)> {
    let v = v.trim().trim_start_matches('v');
    let (core, pre) = v.split_once('-').map_or((v, ""), |(c, p)| (c, p));
    let mut it = core.split('.').map(|n| n.parse::<u64>().ok());
    let (a, b, c) = (it.next()??, it.next().unwrap_or(Some(0))?, it.next().unwrap_or(Some(0))?);
    Some((a, b, c, pre.is_empty(), pre.to_string()))
}

/// True when `latest` is a newer version than `current`. Unparsable versions are never newer.
pub fn newer(current: &str, latest: &str) -> bool {
    match (key(current), key(latest)) {
        (Some(c), Some(l)) => l > c,
        _ => false,
    }
}

/// The client for the manifest and the download: a long overall timeout (the shared API client's 20 s would cut a
/// slow download), a short connect timeout.
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(600))
        .user_agent(concat!("LucentObsidian/", env!("CARGO_PKG_VERSION"), " (Windows)"))
        .build()
        .map_err(|e| e.to_string())
}

fn is_url(s: &str) -> bool {
    s.starts_with("https://") || s.starts_with("http://")
}

/// Why a check found nothing to install.
#[derive(Debug, PartialEq)]
pub enum CheckError {
    /// The manifest does not exist (404): no native release was published yet.
    NoRelease,
    Failed(String),
}

/// Reads the manifest. `Ok(None)`: `current` is the latest version.
pub async fn check(current: &str) -> Result<Option<Release>, CheckError> {
    let feed = feed();
    let text = if is_url(&feed) {
        let resp = client().map_err(CheckError::Failed)?.get(&feed).send().await.map_err(|e| CheckError::Failed(e.to_string()))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(CheckError::NoRelease);
        }
        let resp = resp.error_for_status().map_err(|e| CheckError::Failed(e.to_string()))?;
        resp.text().await.map_err(|e| CheckError::Failed(e.to_string()))?
    } else {
        std::fs::read_to_string(&feed).map_err(|e| CheckError::Failed(format!("{feed}: {e}")))?
    };
    let r = parse(&text).map_err(CheckError::Failed)?;
    Ok(newer(current, &r.version).then_some(r))
}

/// SHA-256 of `bytes` against the release. Pure apart from the hash provider.
pub fn verify(bytes: &[u8], r: &Release) -> Result<(), String> {
    let hash = hex(&sha256(bytes)?);
    if hash != r.sha256 {
        return Err(format!("SHA-256 mismatch: got {hash}, the manifest says {}", r.sha256));
    }
    Ok(())
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 with Windows CNG (BCrypt*: Vista+, no new crate; BCryptHash itself is Windows 10 only).
pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM, BCryptCloseAlgorithmProvider,
        BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash, BCryptHashData, BCryptOpenAlgorithmProvider,
    };
    let mut out = [0u8; 32];
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, None, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0)).ok().map_err(|e| e.to_string())?;
        let mut h = BCRYPT_HASH_HANDLE::default();
        let r = (|| {
            BCryptCreateHash(alg, &mut h, None, None, 0).ok()?;
            for chunk in data.chunks(u32::MAX as usize) {
                BCryptHashData(h, chunk, 0).ok()?;
            }
            BCryptFinishHash(h, &mut out, 0).ok()
        })();
        if !h.is_invalid() {
            let _ = BCryptDestroyHash(h);
        }
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        r.map_err(|e| e.to_string())?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    #[test]
    fn versions_compare_by_number_and_pre_releases_come_first() {
        assert!(newer("0.1.0", "0.1.1"));
        assert!(newer("0.9.9", "0.10.0"));
        assert!(newer("v1.2.3", "2.0"));
        assert!(newer("1.0.0-beta.2", "1.0.0"));
        assert!(!newer("1.0.0", "1.0.0-rc.1"));
        assert!(!newer("1.0.0", "1.0.0"));
        assert!(!newer("1.0.1", "1.0.0"));
        assert!(!newer("1.0.0", "garbage"));
    }

    #[test]
    fn the_manifest_needs_a_complete_windows_entry() {
        let ok = format!(r#"{{"version":"v0.2.0","notes":"Faster","pub_date":"2026-12-06T10:00:00Z","platforms":{{"windows-x86_64":{{"url":"https://x/LucentObsidian_0.2.0_x64-setup.exe","signature":"c2ln","sha256":"{}"}}}}}}"#, SHA.to_uppercase());
        let r = parse(&ok).unwrap();
        assert_eq!((r.version.as_str(), r.notes.as_str(), r.sha256.as_str()), ("0.2.0", "Faster", SHA));
        assert!(parse(r#"{"version":"0.2.0","platforms":{"windows-x86_64":{"url":"u","signature":"s"}}}"#).is_err());
        assert!(parse(r#"{"version":"0.2.0","platforms":{"darwin-aarch64":{"url":"u","signature":"s","sha256":"00"}}}"#).is_err());
        assert!(parse("not json").is_err());
    }

    #[test]
    fn sha256_matches_the_known_vectors() {
        assert_eq!(hex(&sha256(b"").unwrap()), SHA);
        assert_eq!(hex(&sha256(b"abc").unwrap()), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn a_wrong_hash_is_refused() {
        let r = Release { version: "1.0.0".into(), notes: String::new(), pub_date: String::new(), url: String::new(), signature: String::new(), sha256: SHA.into() };
        assert!(verify(b"tampered", &r).unwrap_err().starts_with("SHA-256 mismatch"));
        assert!(verify(b"", &r).is_ok());
    }

}
