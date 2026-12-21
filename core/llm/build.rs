// macOS only, two things:
//
// 1. llama.cpp's Metal code checks the macOS version at run time (`@available`), which calls clang's
//    `__isPlatformVersionAtLeast`. That lives in clang's own runtime library, which rustc's linker call leaves out: when
//    the app is built for an older macOS than the one it is built on (the release's minimum, 11.0), the link fails
//    without it. So on macOS the library is linked in, found next to the C compiler that built llama.cpp.
//
// 2. Apple's on-device model (src/apple.rs): on Apple silicon, swift/apple_model.swift is compiled with swiftc into a
//    static library, for the macOS the app is built for (MACOSX_DEPLOYMENT_TARGET, else 11.0), and the `brevduva_apple`
//    cfg is set. Its Foundation Models framework and Swift's concurrency library come out weak-linked, so the app still
//    starts on macOS 11 to 25; the binary that links it needs `/usr/lib/swift` among its run-time search paths (as
//    Xcode gives every app) to find the concurrency library on macOS 12 and later: src-tauri's build.rs adds it, and
//    this crate's own tests get it here. With an SDK that has no Foundation Models (older than macOS 26's), the module
//    is built without it and says the model isn't there.
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=swift/apple_model.swift");
    println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo::rustc-check-cfg=cfg(brevduva_apple)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    clang_runtime();
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") {
        apple_model();
    }
}

fn clang_runtime() {
    let cc = std::env::var("CC").unwrap_or_else(|_| "clang".into());
    let out = Command::new(&cc).arg("--print-resource-dir").output();
    let Ok(out) = out else {
        println!("cargo:warning=no {cc} to find clang's runtime library with");
        return;
    };
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("lib").join("darwin");
    if dir.join("libclang_rt.osx.a").exists() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    } else {
        println!("cargo:warning=clang's runtime library is not in {}", dir.display());
    }
}

/// What `xcrun` answers, trimmed.
fn xcrun(args: &[&str]) -> Option<String> {
    let out = Command::new("xcrun").args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|s| !s.is_empty())
}

fn apple_model() {
    let sdk = std::env::var("SDKROOT")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| xcrun(&["--sdk", "macosx", "--show-sdk-path"]));
    let Some(sdk) = sdk.map(PathBuf::from) else {
        println!("cargo:warning=no macOS SDK found: built without Apple's on-device model");
        return;
    };
    if !sdk.join("System/Library/Frameworks/FoundationModels.framework").exists() {
        println!(
            "cargo:warning=the macOS SDK {} has no Foundation Models (macOS 26's SDK or later has): built without Apple's on-device model",
            sdk.display()
        );
        return;
    }
    let Some(swiftc) = xcrun(&["--sdk", "macosx", "--find", "swiftc"]) else {
        println!("cargo:warning=no Swift compiler found: built without Apple's on-device model");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let minimum =
        std::env::var("MACOSX_DEPLOYMENT_TARGET").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "11.0".into());
    let source =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")).join("swift/apple_model.swift");
    let lib = out.join("libbrevduva_apple.a");
    let status = Command::new(&swiftc)
        .args([
            "-emit-library",
            "-static",
            "-parse-as-library",
            "-O",
            "-suppress-warnings",
            "-module-name",
            "BrevduvaApple",
        ])
        .arg("-target")
        .arg(format!("arm64-apple-macos{minimum}"))
        .arg("-sdk")
        .arg(&sdk)
        .arg("-module-cache-path")
        .arg(out.join("swift-module-cache"))
        .arg("-o")
        .arg(&lib)
        .arg(&source)
        .status();
    // an SDK with the framework that can't build the bridge is a mistake to see, not one to build around
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => panic!("swiftc could not build {} ({s})", source.display()),
        Err(e) => panic!("swiftc could not be run: {e}"),
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=brevduva_apple");
    // Swift's libraries the bridge names: the SDK's (the system's own, from macOS 10.14.4) and the toolchain's
    // back-deployment shims for an older minimum
    println!("cargo:rustc-link-search=native={}", sdk.join("usr/lib/swift").display());
    if let Some(toolchain) = Path::new(&swiftc).parent().and_then(Path::parent) {
        println!("cargo:rustc-link-search=native={}", toolchain.join("lib/swift/macosx").display());
    }
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-cfg=brevduva_apple");
}
