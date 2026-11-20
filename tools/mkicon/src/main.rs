//! Renders assets/icon.svg to:
//! - assets/icon-512.png        Linux app-menu icon, macOS Dock icon at run time
//! - assets/icon-64.rgba        raw RGBA for the window icon (no image decoder needed)
//! - assets/awak.icns           macOS app bundle icon (PNG-based icns)

use std::path::Path;

use resvg::{tiny_skia, usvg};

fn render(tree: &usvg::Tree, size: u32) -> tiny_skia::Pixmap {
    let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
    let scale = size as f32 / tree.size().width();
    resvg::render(tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    pixmap
}

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let svg = std::fs::read(assets.join("icon.svg")).unwrap();
    let tree = usvg::Tree::from_data(&svg, &usvg::Options::default()).unwrap();

    render(&tree, 512).save_png(assets.join("icon-512.png")).unwrap();

    // Straight (not premultiplied) RGBA, as window icons expect.
    let small = render(&tree, 64);
    let rgba: Vec<u8> = small
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    std::fs::write(assets.join("icon-64.rgba"), rgba).unwrap();

    // icns: "icns" + total length, then (type, length, PNG data) entries.
    let entries = [
        ("icp4", 16), ("icp5", 32), ("icp6", 64), ("ic07", 128), ("ic08", 256), ("ic09", 512), ("ic10", 1024),
        ("ic11", 32), ("ic12", 64), ("ic13", 256), ("ic14", 512),
    ];
    let mut body = Vec::new();
    for (kind, size) in entries {
        let png = render(&tree, size).encode_png().unwrap();
        body.extend_from_slice(kind.as_bytes());
        body.extend_from_slice(&((png.len() + 8) as u32).to_be_bytes());
        body.extend_from_slice(&png);
    }
    let mut icns = b"icns".to_vec();
    icns.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    icns.extend_from_slice(&body);
    std::fs::write(assets.join("awak.icns"), icns).unwrap();
    println!("wrote icon-512.png, icon-64.rgba, awak.icns");
}
