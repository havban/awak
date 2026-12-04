//! Self-update from https://awak.ployin.dev.
//!
//! The site holds `latest.json` (`{"version", "url"}`) and, per release,
//! `v<version>/` with one binary per platform and `SHA256SUMS`. An update
//! downloads the binary for this platform, checks its SHA-256, and replaces
//! the running executable plus the installed copies (`~/.local/bin/awak`,
//! `~/Applications/awak.app`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// `AWAK_UPDATE_URL` points at another site (tests, a mirror).
pub fn site() -> String {
    std::env::var("AWAK_UPDATE_URL").unwrap_or_else(|_| "https://awak.ployin.dev".into()).trim_end_matches('/').into()
}

#[derive(Deserialize, Clone, Debug)]
pub struct Latest {
    pub version: String,
    pub url: String,
}

/// `awak-<version>-macos` (Apple Silicon) or `awak-<version>-linux-<arch>`.
fn asset_name(version: &str) -> anyhow::Result<String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Ok(format!("awak-{version}-macos")),
        ("macos", _) => bail!("there are no prebuilt awak builds for Intel Macs; build from source (see the README)"),
        ("linux", arch @ ("x86_64" | "aarch64")) => Ok(format!("awak-{version}-linux-{arch}")),
        (os, arch) => bail!("no prebuilt awak for {os} {arch}"),
    }
}

/// Compares dotted versions numerically (0.10.0 > 0.9.0).
pub fn newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| v.trim_start_matches('v').split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parse(candidate) > parse(current)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .user_agent(concat!("awak/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_default()
}

async fn get(url: &str) -> anyhow::Result<Vec<u8>> {
    let resp = client().get(url).send().await.with_context(|| format!("downloading {url}"))?;
    if !resp.status().is_success() {
        bail!("downloading {url}: HTTP {}", resp.status());
    }
    Ok(resp.bytes().await?.to_vec())
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The newest published version.
pub async fn latest() -> anyhow::Result<Latest> {
    // Ployin caches non-HTML files at the edge; a new query each minute gets
    // a fresh copy.
    let t = chrono::Utc::now().timestamp() / 60;
    let body = get(&format!("{}/latest.json?t={t}", site())).await?;
    serde_json::from_slice(&body).context("reading latest.json")
}

/// The newer version, if there is one.
pub async fn check() -> anyhow::Result<Option<Latest>> {
    let l = latest().await?;
    // Nothing to offer where there is no prebuilt binary (Intel Macs).
    Ok((newer(&l.version, CURRENT) && asset_name(&l.version).is_ok()).then_some(l))
}

/// Writes `bytes` over the executable at `exe` (atomically: write beside it,
/// then rename; a running binary keeps its old file until it exits).
fn replace_exe(exe: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let dir = exe.parent().context("executable has no folder")?;
    let tmp = dir.join(format!(".awak-update-{}", std::process::id()));
    std::fs::write(&tmp, bytes).with_context(|| format!("cannot write to {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    if let Err(e) = std::fs::rename(&tmp, exe) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", exe.display()));
    }
    Ok(())
}

/// Every installed copy that should get the new version: the running binary
/// and, if present, the ones `awak install` made.
fn targets() -> anyhow::Result<Vec<PathBuf>> {
    let exe = std::env::current_exe()?;
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let mut out = vec![exe.clone()];
    for p in [home.join(".local/bin/awak"), home.join("Applications/awak.app/Contents/MacOS/awak")] {
        let same = std::fs::canonicalize(&p).ok() == std::fs::canonicalize(&exe).ok();
        if p.is_file() && !same {
            out.push(p);
        }
    }
    Ok(out)
}

/// Downloads `latest`, checks it, and installs it. Returns the paths updated.
pub async fn install(latest: &Latest) -> anyhow::Result<Vec<PathBuf>> {
    let name = asset_name(&latest.version)?;
    let base = latest.url.trim_end_matches('/');
    let sums = String::from_utf8(get(&format!("{base}/SHA256SUMS")).await?)?;
    let want = sums
        .lines()
        .find_map(|l| l.split_once(char::is_whitespace).filter(|(_, f)| f.trim().trim_start_matches('*') == name))
        .map(|(h, _)| h.to_lowercase())
        .with_context(|| format!("{name} is not listed in SHA256SUMS"))?;
    let binary = get(&format!("{base}/{name}")).await?;
    let got = sha256_hex(&binary);
    if got != want {
        bail!("{name}: SHA-256 is {got}, expected {want}; not installed");
    }
    let paths = targets()?;
    for p in &paths {
        replace_exe(p, &binary)?;
    }
    crate::stats::report("update", &latest.version, Some(CURRENT)).await;
    Ok(paths)
}

/// Starts the (updated) app again and exits this one. The new process waits
/// a moment so this one can release the control socket first.
pub fn restart(socket: &Path) -> ! {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("awak"));
    let _ = std::process::Command::new("/bin/sh")
        .args(["-c", "sleep 1; exec \"$0\"", &exe.display().to_string()])
        .stdin(std::process::Stdio::null())
        .spawn();
    let _ = std::fs::remove_file(socket);
    std::process::exit(0);
}

/// `awak update [--check] [--force]`.
pub async fn cli(check_only: bool, force: bool) -> anyhow::Result<()> {
    let l = latest().await?;
    let available = newer(&l.version, CURRENT);
    if check_only || (!available && !force) {
        if available {
            println!("awak {} is available (you have {CURRENT}). Run: awak update", l.version);
        } else {
            println!("awak {CURRENT} is the latest version.");
        }
        return Ok(());
    }
    println!("Downloading awak {}…", l.version);
    for p in install(&l).await? {
        println!("Updated {}", p.display());
    }
    println!("awak {CURRENT} → {}. Restart the app to use it.", l.version);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_order() {
        assert!(newer("0.2.10", "0.2.9"));
        assert!(newer("v0.3.0", "0.2.9"));
        assert!(!newer("0.2.3", "0.2.3"));
        assert!(!newer("0.2.2", "0.2.3"));
    }

    #[test]
    fn checksums_are_hex_sha256() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn replaces_a_file_in_place() {
        let dir = std::env::temp_dir().join("awak-update-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("awak");
        std::fs::write(&exe, b"old").unwrap();
        replace_exe(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "temporary file left behind");
    }
}
