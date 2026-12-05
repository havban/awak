//! Download statistics: `awak install` (run by install.sh) and `awak update`
//! (the command and the app's Update button) each report one event to the
//! owner's Ployin project "tracker". Nothing else is ever reported.
//!
//! The event holds the versions, the OS and architecture, and a random id
//! made on first use (to tell new installs from updates). The server adds the
//! address and country itself (`$request.ip()`); the tracker's policy only
//! accepts that address. AWAK_NO_TRACKING=1 turns it off. It never delays or
//! fails an install: errors are ignored and it gives up after a few seconds.

use std::time::Duration;

const URL: &str = "https://tracker.ployin.dev/rest/v1/awak_downloads";
/// The project's anon key: public by design; its only right here is to add
/// download events (no reading).
const ANON_KEY: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9.eyJhdWQiOiJwbG95aW4tcHJvamVjdCIsInJvbGUiOiJhbm9uIiwicmVmIjoiNmIwMWMxNzIxY2M2ZDViZjJiODk0ZDhlIiwidiI6MSwiaWF0IjoxNzk1Mjc3MTgxfQ.KKKFgUqKPIXzgiDtzJHozAGLwr9I5uwo2461cKo6GeU"; // gitleaks:allow nosemgrep: generic.secrets.security.detected-jwt-token.detected-jwt-token

pub fn enabled() -> bool {
    !std::env::var("AWAK_NO_TRACKING").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// A random id for this installation, kept in the data folder.
fn install_id() -> String {
    let path = crate::data_dir().join("install-id");
    if let Ok(id) = std::fs::read_to_string(&path)
        && id.trim().len() >= 16 {
            return id.trim().to_string();
        }
    let id = uuid::Uuid::new_v4().simple().to_string();
    let _ = std::fs::create_dir_all(crate::data_dir());
    let _ = std::fs::write(&path, &id);
    id
}

/// Reports an install or update of `version` (from `from`, for updates).
pub async fn report(event: &str, version: &str, from: Option<&str>) {
    if !enabled() {
        return;
    }
    let body = serde_json::json!({
        "event": event,
        "version": version.trim_start_matches('v'),
        "from": from,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "install_id": install_id(),
        "ip": "$request.ip()",
        "country": "$request.country()",
    });
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(4)).build() else { return };
    let r = client
        .post(URL)
        .header("apikey", ANON_KEY)
        .header("Authorization", format!("Bearer {ANON_KEY}"))
        .json(&body)
        .send()
        .await;
    if let Err(e) = r {
        tracing::debug!("download statistics: {e}");
    }
}
