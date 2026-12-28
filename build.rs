// Symbol und Versionsangabe für Windows. stimmpult.res entsteht mit: zig rc symbol/stimmpult.rc
fn main() {
    println!("cargo:rerun-if-changed=symbol/stimmpult.res");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg-bins={}/symbol/stimmpult.res", env!("CARGO_MANIFEST_DIR"));
    }
}
