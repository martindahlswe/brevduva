// llama.cpp's Metal code checks the macOS version at run time (`@available`), which calls clang's
// `__isPlatformVersionAtLeast`. That lives in clang's own runtime library, which rustc's linker call leaves out: when the
// app is built for an older macOS than the one it is built on (the release's minimum, 11.0), the link fails without it.
// So on macOS the library is linked in, found next to the C compiler that built llama.cpp.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let cc = std::env::var("CC").unwrap_or_else(|_| "clang".into());
    let out = std::process::Command::new(&cc).arg("--print-resource-dir").output();
    let Ok(out) = out else {
        println!("cargo:warning=no {cc} to find clang's runtime library with");
        return;
    };
    let dir = std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).join("lib").join("darwin");
    if dir.join("libclang_rt.osx.a").exists() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static=clang_rt.osx");
    } else {
        println!("cargo:warning=clang's runtime library is not in {}", dir.display());
    }
}
