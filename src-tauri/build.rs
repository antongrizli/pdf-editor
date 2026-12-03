fn main() {
    let manifest = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let helper = manifest.join("../crates/ocr/native/Inpaint.swift");
    println!("cargo:rerun-if-changed={}", helper.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
            Ok("aarch64") => "arm64",
            Ok("x86_64") => "x86_64",
            _ => panic!("Unsupported macOS architecture"),
        };
        let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
        let status = std::process::Command::new("swiftc")
            .args(["-O", "-target", &format!("{arch}-apple-macos14.0")])
            .arg(&helper)
            .arg("-o")
            .arg(output.join("scan-inpaint"))
            .status()
            .expect("Swift is required to build the scan background helper");
        assert!(
            status.success(),
            "Could not build the scan background helper"
        );
    }
    tauri_build::build()
}
