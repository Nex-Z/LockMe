fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=../../src/LockMe.ico");
    println!("cargo:rerun-if-changed=panel.manifest");
    println!("cargo:rerun-if-changed=resources.rc");
    let resource = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("panel.res");
    let result = std::process::Command::new("windres.exe")
        .args(["resources.rc", "-O", "res", "-o"])
        .arg(&resource)
        .status()
        .expect("Install MinGW windres");
    assert!(result.success(), "Window resources failed");
    println!("cargo:rustc-link-arg=/MANIFEST:NO");
    println!("cargo:rustc-link-arg={}", resource.display());
}
