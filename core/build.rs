// The core's own tests on a Mac: Swift's concurrency library, which Apple's on-device model needs (brevduva-llm's Swift
// bridge), is found through the run-time search path, as in the app (src-tauri/build.rs).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
}
