//! `awak install`: makes the single binary easy to start.
//!
//! - Copies itself to ~/.local/bin/awak (so `awak` works in a terminal).
//! - macOS: creates ~/Applications/awak.app around a copy of the binary, so
//!   it shows up in Launchpad, Spotlight and the Dock.
//! - Linux: writes a menu entry (~/.local/share/applications/awak.desktop).

use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()))
}

fn copy_exe(exe: &Path, to: &Path) -> anyhow::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::canonicalize(exe).ok() == std::fs::canonicalize(to).ok() {
        return Ok(());
    }
    // Write next to the target and rename, so a running copy is not
    // overwritten in place.
    let tmp = to.with_extension("new");
    std::fs::copy(exe, &tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, to)?;
    Ok(())
}

const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>awak</string>
  <key>CFBundleDisplayName</key><string>awak</string>
  <key>CFBundleIdentifier</key><string>dev.awak.app</string>
  <key>CFBundleExecutable</key><string>awak</string>
  <key>CFBundleIconFile</key><string>awak</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>@VERSION@</string>
  <key>CFBundleShortVersionString</key><string>@VERSION@</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#;

const DESKTOP: &str = "[Desktop Entry]
Type=Application
Name=awak
Comment=Workspaces for Claude Code agents
Exec=@EXEC@
Icon=awak
Terminal=false
Categories=Development;
";

pub fn run(no_app: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let bin = home().join(".local/bin/awak");
    copy_exe(&exe, &bin)?;
    println!("Installed {}", bin.display());

    if !no_app {
        if cfg!(target_os = "macos") {
            let app = home().join("Applications/awak.app/Contents");
            copy_exe(&exe, &app.join("MacOS/awak"))?;
            std::fs::write(app.join("Info.plist"), INFO_PLIST.replace("@VERSION@", env!("CARGO_PKG_VERSION")))?;
            std::fs::create_dir_all(app.join("Resources"))?;
            std::fs::write(app.join("Resources/awak.icns"), crate::icon::ICNS)?;
            // Tell Launch Services about the new app (harmless if it fails).
            let _ = std::process::Command::new("/usr/bin/touch").arg(app.parent().unwrap()).status();
            println!("Installed {}", app.parent().unwrap().display());
        } else {
            let icon = home().join(".local/share/icons/hicolor/512x512/apps/awak.png");
            std::fs::create_dir_all(icon.parent().unwrap())?;
            std::fs::write(&icon, crate::icon::PNG_512)?;
            let desktop = home().join(".local/share/applications/awak.desktop");
            std::fs::create_dir_all(desktop.parent().unwrap())?;
            std::fs::write(&desktop, DESKTOP.replace("@EXEC@", &bin.display().to_string()))?;
            println!("Installed {}", desktop.display());
        }
    }

    let path = std::env::var("PATH").unwrap_or_default();
    let dir = bin.parent().unwrap().display().to_string();
    if !path.split(':').any(|p| p == dir) {
        println!("Note: {dir} is not on your PATH. Add it to use `awak` in a terminal:");
        println!("  echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc");
    }
    println!("Start it with: awak");
    Ok(())
}
