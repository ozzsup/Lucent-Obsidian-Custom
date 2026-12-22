//! Manual, read-only checks of upstream releases. No binary installation.
use std::sync::atomic::{AtomicBool, Ordering};

use lucent_core::diagnostics;
use lucent_core::host::HostRef;
use lucent_core::updater::{self, CheckError, Release};
use serde_json::{Value, json};

/// Serialize explicit, read-only release checks.
static BUSY: AtomicBool = AtomicBool::new(false);
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The `update` payload of a check's outcome. Pure.
pub fn checked(r: &Result<Option<Release>, CheckError>) -> Value {
    match r {
        Ok(Some(rel)) => json!({ "state": "available", "release": rel }),
        Ok(None) => json!({ "state": "latest" }),
        Err(CheckError::NoRelease) => json!({ "state": "no-release" }),
        Err(CheckError::Failed(e)) => json!({ "state": "error", "error": e }),
    }
}

pub async fn check(host: HostRef) {
    if BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    host.emit("update", json!({ "state": "checking" }));
    let r = updater::check(VERSION).await;
    if let Err(CheckError::Failed(e)) = &r {
        diagnostics::note("updater", "error", e);
    }
    BUSY.store(false, Ordering::SeqCst);
    host.emit("update", checked(&r));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_check_outcome_has_its_state() {
        let rel = Release { version: "9.9.9".into(), notes: "n".into(), pub_date: String::new(), url: "u".into(), signature: "s".into(), sha256: "0".repeat(64) };
        assert_eq!(checked(&Ok(Some(rel)))["release"]["version"], "9.9.9");
        assert_eq!(checked(&Ok(None))["state"], "latest");
        assert_eq!(checked(&Err(CheckError::NoRelease))["state"], "no-release");
        assert_eq!(checked(&Err(CheckError::Failed("offline".into())))["error"], "offline");
    }
}
