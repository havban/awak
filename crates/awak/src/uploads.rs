//! Files pasted or dropped into a message box (the chat, a new job's
//! instructions). The web app uploads them here; the window saves pasted
//! images here. The message then carries the file's path, and Claude reads it
//! from there: every chat gets this folder with --add-dir, so no permission
//! prompt per file. Files older than 30 days are removed on the next save.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

pub fn dir(data: &Path) -> PathBuf {
    data.join("uploads")
}

/// Saves `bytes` as `<random>-<name>` in the uploads folder; returns its path.
pub fn save(data: &Path, name: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    let dir = dir(data);
    std::fs::create_dir_all(&dir)?;
    prune(&dir);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let path = dir.join(format!("{}-{}", &id[..8], clean_name(name)));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).map(|t| now.duration_since(t).unwrap_or_default() > KEEP);
        if old.unwrap_or(false) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A file name safe on every system: letters, digits, `.`, `-` and `_`;
/// no leading dot; at most 80 characters (the extension kept).
pub fn clean_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    while s.starts_with('.') {
        s.remove(0);
    }
    if s.len() > 80 {
        let ext = s.rfind('.').map(|i| s[i..].to_string()).filter(|e| e.len() <= 10).unwrap_or_default();
        s.truncate(80 - ext.len());
        s.push_str(&ext);
    }
    if s.is_empty() { "file".into() } else { s }
}

/// The text a message gets for attached files: one path per line.
pub fn mention(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n")
}

/// Paths from clipboard text that is a list of `file://` URLs (what Linux
/// file managers and Finder put there when files are copied); None if the
/// text is anything else.
pub fn file_urls(text: &str) -> Option<Vec<PathBuf>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    if lines.is_empty() {
        return None;
    }
    lines.iter().map(|l| l.strip_prefix("file://").map(|p| PathBuf::from(percent_decode(p.trim_start_matches("localhost"))))).collect()
}

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(clean_name("Screen Shot 2026.png"), "Screen_Shot_2026.png");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name(".env"), "env");
        assert_eq!(clean_name(""), "file");
        let long = format!("{}.pdf", "a".repeat(200));
        let c = clean_name(&long);
        assert_eq!(c.len(), 80);
        assert!(c.ends_with(".pdf"));
    }

    #[test]
    fn urls() {
        assert_eq!(
            file_urls("file:///home/me/My%20File.png\nfile:///tmp/a.txt\n"),
            Some(vec![PathBuf::from("/home/me/My File.png"), PathBuf::from("/tmp/a.txt")])
        );
        assert_eq!(file_urls("file://localhost/tmp/x"), Some(vec![PathBuf::from("/tmp/x")]));
        assert_eq!(file_urls("hello file:///x"), None);
        assert_eq!(file_urls(""), None);
        assert_eq!(percent_decode("100%"), "100%");
    }

    #[test]
    fn saves_and_prunes() {
        let d = std::env::temp_dir().join(format!("awak-up-{}", uuid::Uuid::new_v4().simple()));
        let p = save(&d, "a b.txt", b"hi").unwrap();
        assert!(p.starts_with(dir(&d)));
        assert!(p.file_name().unwrap().to_str().unwrap().ends_with("-a_b.txt"));
        assert_eq!(std::fs::read(&p).unwrap(), b"hi");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
