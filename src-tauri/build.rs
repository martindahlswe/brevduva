// The app's own commands are declared here, which makes Tauri generate an allow-<command> permission for each. The
// window's page is on the loopback proxy (a "remote" origin to Tauri), and Tauri refuses any command a capability doesn't
// grant it by name: capabilities/default.json lists them.
const COMMANDS: &[&str] = &["bridge_ready", "focus_window", "open_talk", "talk_apps", "set_talk_app", "set_native_look", "set_menubar", "spike_log", "spike_menu", "spike_notify", "spike_delivered", "spike_snapshot"];

fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)))
        .expect("the Tauri build step");
}
