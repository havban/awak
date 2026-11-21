//! The web app (web/, built with `bun run build`) is embedded into the
//! binary from web/dist. A checkout without a build gets a placeholder page
//! so the crate still compiles.

fn main() {
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    println!("cargo:rerun-if-changed={}", dist.display());
    if !dist.join("index.html").exists() {
        std::fs::create_dir_all(&dist).expect("create web/dist");
        std::fs::write(
            dist.join("index.html"),
            "<!doctype html><title>awak</title><p>This awak was built without the web app. \
             Run <code>bun install && bun run build</code> in <code>web/</code> and rebuild.</p>",
        )
        .expect("write placeholder");
    }
}
