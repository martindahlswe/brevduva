// The app's own commands are declared here, which makes Tauri generate an allow-<command> permission for each. Tauri
// refuses any command a capability doesn't grant by name: capabilities/ lists them.
const COMMANDS: &[&str] = &[
    "bridge_ready",
    "focus_window",
    "open_app_window",
    "close_app_window",
    "close_window",
    "print_document",
    "update_notice",
    "update_notice_action",
    "open_talk",
    "talk_apps",
    "set_talk_app",
    "set_language",
    "set_view",
    "set_native_look",
    "set_menubar",
    "toggle_menu",
    "spike_log",
    "spike_menu",
    "spike_notify",
    "spike_delivered",
    "spike_snapshot",
    "spike_buttons",
    "spike_theme",
    "events",
    "page_memory",
    "quick_compose",
    "pick_model_file",
    "old_folder",
    "old_folder_start_fresh",
];

fn main() {
    // the release key's public half (updater.rs PUBKEY), given by stage.mjs
    println!("cargo:rerun-if-env-changed=BREVDUVA_UPDATER_PUBKEY");
    // Apple's on-device model (brevduva-llm's Swift bridge, on Apple silicon): Swift's concurrency library is found
    // through the run-time search path from macOS 12 on, as in every app Xcode builds; without it the model can't answer
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    println!("cargo:rerun-if-changed=capabilities");
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS))
            .capabilities_path_pattern(capabilities(with_checks())),
    )
    .expect("the Tauri build step");
}

/// Development builds and the bench feature: the ones where the checks' hooks (spike_*) do something.
fn with_checks() -> bool {
    std::env::var_os("CARGO_FEATURE_BENCH").is_some() || std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some()
}

/// The capability files for this build: capabilities/checks/ (the hooks' permissions) only where the hooks do something.
fn capabilities(checks: bool) -> &'static str {
    if checks {
        "./capabilities/**/*"
    } else {
        "./capabilities/*"
    }
}
