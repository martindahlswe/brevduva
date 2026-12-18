//! The smart features' "Use a model file I already have…" (Settings › Smart features): the system's open dialog for
//! a GGUF file, whose path the page then gives the service (PUT /api/smart/file). The page can't learn a file's path
//! from a file input, so the shell asks.

#[tauri::command]
pub async fn pick_model_file(webview: tauri::WebviewWindow) -> Option<String> {
    rfd::AsyncFileDialog::new()
        .set_title(crate::lang::tr("Choose a model file"))
        .add_filter(crate::lang::tr("GGUF model"), &["gguf"])
        .set_parent(&webview)
        .pick_file()
        .await
        .map(|f| f.path().to_string_lossy().into_owned())
}
