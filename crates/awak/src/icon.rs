//! The app icon (assets/icon.svg, rendered by tools/mkicon).

#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub const SVG: &[u8] = include_bytes!("../../../assets/icon.svg");
pub const PNG_512: &[u8] = include_bytes!("../../../assets/icon-512.png");
pub const ICNS: &[u8] = include_bytes!("../../../assets/awak.icns");

#[cfg(feature = "gui")]
const RGBA_64: &[u8] = include_bytes!("../../../assets/icon-64.rgba");

/// Window icon (Linux title bars and task switchers; macOS ignores it).
#[cfg(feature = "gui")]
pub fn window() -> Option<iced::window::Icon> {
    iced::window::icon::from_rgba(RGBA_64.to_vec(), 64, 64).ok()
}

/// Shows the icon in the Dock. A binary started outside an app bundle
/// otherwise gets the generic "exec" icon.
#[cfg(all(feature = "gui", target_os = "macos"))]
pub fn set_dock_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(PNG_512);
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else { return };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: called on the main thread with a valid image.
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

#[cfg(all(feature = "gui", not(target_os = "macos")))]
pub fn set_dock_icon() {}
