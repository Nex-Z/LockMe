include!("../tools/exe_resources.rs");
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_version("..", "LockMe Control Panel");
    }
}
