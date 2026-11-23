//! Files on the clipboard, for pasting into a message box (see uploads.rs).

use std::path::{Path, PathBuf};

/// Paths of the files copied (in Finder), or a copied image (a screenshot)
/// saved as PNG in the uploads folder. None: no files; paste the text.
#[cfg(target_os = "macos")]
pub fn files(data: &Path) -> Option<Vec<PathBuf>> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString};
    use objc2_foundation::NSURL;

    let pb = NSPasteboard::generalPasteboard();
    let mut paths = Vec::new();
    for item in pb.pasteboardItems().map(|a| a.to_vec()).unwrap_or_default() {
        // SAFETY (all three): AppKit's constants, valid for the program's life.
        let Some(url) = item.stringForType(unsafe { NSPasteboardTypeFileURL }) else { continue };
        // Finder puts file reference URLs (file:///.file/id=…); resolve them.
        if let Some(p) = NSURL::URLWithString(&url).and_then(|u| u.filePathURL()).and_then(|u| u.path()) {
            paths.push(PathBuf::from(p.to_string()));
        }
    }
    if !paths.is_empty() {
        return Some(paths);
    }
    // Copied text often carries a picture of itself too (Excel, Keynote):
    // text wins, so only an image without text is attached.
    if pb.stringForType(unsafe { NSPasteboardTypeString }).is_some_and(|s| !s.to_string().trim().is_empty()) {
        return None;
    }
    let png = pb.dataForType(unsafe { NSPasteboardTypePNG })?;
    crate::uploads::save(data, &pasted_name("png"), &png.to_vec()).ok().map(|p| vec![p])
}

/// Elsewhere copied files arrive as text (file:// URLs), handled on paste.
#[cfg(not(target_os = "macos"))]
pub fn files(_data: &Path) -> Option<Vec<PathBuf>> {
    None
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pasted_name(ext: &str) -> String {
    format!("pasted-{}.{ext}", chrono::Local::now().format("%Y%m%d-%H%M%S"))
}
