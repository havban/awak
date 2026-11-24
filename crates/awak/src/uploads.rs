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

/// The files attached to a message: lines that are just the path of an
/// existing file (what `mention` writes, or a path pasted on its own line).
/// Returns the message without them, and the files.
pub fn attachments(text: &str) -> (String, Vec<PathBuf>) {
    let mut files = vec![];
    let mut rest = vec![];
    for line in text.lines() {
        let p = Path::new(line.trim());
        if p.is_absolute() && p.is_file() {
            files.push(p.to_path_buf());
            continue;
        }
        // An uploaded file inside a line ("how do I start the run? /Users/…/
        // uploads/3ce567f9-pasted.png"); its folder may hold spaces
        // ("Application Support").
        let mut line = line.to_string();
        while let Some((start, end)) = upload_in(&line) {
            files.push(PathBuf::from(&line[start..end]));
            line.replace_range(start..end, "");
        }
        if !line.trim().is_empty() || files.is_empty() {
            rest.push(line.trim_end().to_string());
        }
    }
    (rest.join("\n").trim().to_string(), files)
}

/// Where an uploaded file's path is in a line: after `uploads/`, a saved
/// name (`3ce567f9-…`); before it, the path from a `/` (or `C:\`) at the
/// line's start or after a space, the first such that names a file.
fn upload_in(line: &str) -> Option<(usize, usize)> {
    let mut from = 0;
    while let Some(i) = line[from..].find("uploads").map(|i| i + from) {
        from = i + 1;
        let after = &line[i + "uploads".len()..];
        let Some(name) = after.strip_prefix('/').or_else(|| after.strip_prefix('\\')) else { continue };
        let len = name.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))).unwrap_or(name.len());
        let saved = &name[..len];
        if saved.len() < 10 || !saved[..8].chars().all(|c| c.is_ascii_hexdigit()) || saved.as_bytes()[8] != b'-' {
            continue;
        }
        let end = i + "uploads".len() + 1 + len;
        let starts = line[..i].char_indices().filter(|&(p, c)| {
            let begins = p == 0 || line[..p].ends_with(char::is_whitespace);
            begins && (c == '/' || (c.is_ascii_alphabetic() && line[p..].get(1..3) == Some(":\\")))
        });
        for (p, _) in starts {
            if Path::new(&line[p..end]).is_file() {
                return Some((p, end));
            }
        }
    }
    None
}

pub fn is_image(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"))
}

/// A file's name as shown: an upload's without the random prefix `save`
/// added.
pub fn shown_name(p: &Path) -> String {
    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let uploaded = p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "uploads");
    match name.split_once('-') {
        Some((id, rest)) if uploaded && id.len() == 8 && id.chars().all(|c| c.is_ascii_hexdigit()) && !rest.is_empty() => rest.to_string(),
        _ => name,
    }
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

    /// Attached files come out of the message text; other lines stay.
    #[test]
    fn attachments_in_a_message() {
        let data = std::env::temp_dir().join(format!("awak-attach-test-{}", std::process::id()));
        let shot = save(&data, "Screen Shot.png", b"png").unwrap();
        let notes = save(&data, "notes.txt", b"hi").unwrap();
        let text = format!("why do we still have this list\n{}\n{}\n/no/such/file.png", shot.display(), notes.display());
        let (rest, files) = attachments(&text);
        assert_eq!(rest, "why do we still have this list\n/no/such/file.png", "a missing file stays as text");
        assert_eq!(files, [shot.clone(), notes.clone()]);
        assert!(is_image(&shot) && !is_image(&notes));
        assert_eq!((shown_name(&shot).as_str(), shown_name(&notes).as_str()), ("Screen_Shot.png", "notes.txt"));
        assert_eq!(shown_name(Path::new("/home/me/abcdef12-report.pdf")), "abcdef12-report.pdf", "only uploads lose the prefix");
        assert_eq!(attachments(&shot.display().to_string()).0, "", "just a file");
        // Inside a line, its folder with a space in it (macOS "Application Support").
        let spaced = save(&data.join("Application Support/awak"), "pasted.png", b"png").unwrap();
        let (rest, files) = attachments(&format!("how do I start the run? {} and/or this", spaced.display()));
        assert_eq!((rest.as_str(), files), ("how do I start the run?  and/or this", vec![spaced.clone()]));
        assert_eq!(attachments("see /tmp/uploads/12345678-gone.png").1, Vec::<PathBuf>::new(), "not a file: text");
        let _ = std::fs::remove_dir_all(&data);
    }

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
