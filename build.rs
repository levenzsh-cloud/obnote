//! Windows-only: embed icon + version resource into obnote.exe.
//! No-op on macOS/Linux. The .ico is generated from assets/icon.svg
//! by scripts/generate-icons.sh; when it is absent (fresh checkout
//! on a machine without an SVG rasterizer) the build still succeeds
//! and simply ships without an embedded icon.

fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("build/icons/icon.ico").exists() {
            res.set_icon("build/icons/icon.ico");
        }
        res.set("ProductName", "ObNote")
            .set("FileDescription", "ObNote — local-first, AI-native notes")
            .set("CompanyName", "ObNote contributors")
            .set("LegalCopyright", "ObNote contributors")
            .set("OriginalFilename", "obnote.exe");
        // FileVersion/ProductVersion come from CARGO_PKG_VERSION
        // automatically via winresource's defaults.
        if let Err(e) = res.compile() {
            println!("cargo:warning=winresource failed: {e}");
        }
        println!("cargo:rerun-if-changed=build/icons/icon.ico");
    }
}
