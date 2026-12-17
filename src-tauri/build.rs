// The app's own commands are declared here, which makes Tauri generate an allow-<command> permission for each. The
// window's page is on the loopback proxy (a "remote" origin to Tauri), and Tauri refuses any command a capability doesn't
// grant it by name: capabilities/default.json lists them.
const COMMANDS: &[&str] = &["bridge_ready", "focus_window", "open_app_window", "close_app_window", "close_window", "print_document", "update_notice", "update_notice_action", "open_talk", "talk_apps", "set_talk_app", "set_language", "set_view", "set_native_look", "set_menubar", "toggle_menu", "spike_log", "spike_menu", "spike_notify", "spike_delivered", "spike_snapshot", "spike_buttons", "spike_theme", "events", "page_memory", "quick_compose", "pick_model_file", "old_folder", "old_folder_start_fresh"];

fn main() {
    // the release key's public half (updater.rs PUBKEY), given by stage.mjs
    println!("cargo:rerun-if-env-changed=BREVDUVA_UPDATER_PUBKEY");
    // Apple's on-device model (brevduva-llm's Swift bridge, on Apple silicon): Swift's concurrency library is found
    // through the run-time search path from macOS 12 on, as in every app Xcode builds; without it the model can't answer
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    }
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)))
        .expect("the Tauri build step");
}
