include!("../../tools/exe_resources.rs");
fn main() {
    println!("cargo:rustc-check-cfg=cfg(bundled)");
    println!("cargo:rerun-if-env-changed=LOCKME_BUNDLE_DIR");
    if let Some(root) = std::env::var_os("LOCKME_BUNDLE_DIR") {
        embed_version("../..", "LockMe Bluetooth Monitor");
        let root = std::path::PathBuf::from(root);
        for name in ["lockme_provider.dll", "lockme-boot.exe"] {
            assert!(
                root.is_absolute() && root.join(name).is_file(),
                "Build the Windows components first"
            );
            println!("cargo:rerun-if-changed={}", root.join(name).display());
        }
        println!("cargo:rustc-cfg=bundled");
    }
}
