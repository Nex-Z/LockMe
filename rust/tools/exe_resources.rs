// Shared by the GPUI application and the bundled Windows tray program.
fn embed_version(root: &str, description: &str) {
    use std::{fs, path::PathBuf, process::Command};
    let base = PathBuf::from(root).canonicalize().unwrap();
    for asset in [
        "../src/LockMe.ico",
        "panel/panel.manifest",
        "panel/resources.rc",
    ] {
        println!("cargo:rerun-if-changed={root}/{asset}");
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let input = out.join("LockMe.rc");
    let resource = out.join("LockMe.res");
    let version = env!("CARGO_PKG_VERSION");
    let tuple = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let source = fs::read_to_string(base.join("panel/resources.rc"))
        .unwrap()
        .replace("@VERSION@", version)
        .replace("@NUMBERS@", &tuple)
        .replace("@DESCRIPTION@", description)
        .replace("@PROGRAM@", env!("CARGO_PKG_NAME"));
    fs::write(&input, source).unwrap();
    let result = Command::new("windres.exe")
        .current_dir(&base)
        .arg(input)
        .args(["-O", "res", "-o"])
        .arg(&resource)
        .status()
        .expect("Install MinGW windres");
    assert!(result.success(), "Window resources failed");
    println!("cargo:rustc-link-arg=/MANIFEST:NO");
    println!("cargo:rustc-link-arg={}", resource.display());
}
