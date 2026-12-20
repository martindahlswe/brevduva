//! The routes as a service of their own on loopback, behind the app's token. The app never runs this (it serves the
//! same router in-process); the end-to-end checks in `conformance/compare.mjs` do, against the test stack. Its
//! settings come from the environment:
//!   BREVDUVA_DATA   the data folder (created if missing)
//!   BREVDUVA_KEY    the folder's key, 32 bytes as base64 (what the app keeps in the keychain)
//!   BREVDUVA_TOKEN  the app's token (at least 32 characters); without it, no request needs one
//!   BREVDUVA_PORT   the port on 127.0.0.1 (0 picks a free one)
//!   BREVDUVA_NO_BACKGROUND=1  no IDLE connections or background syncs
//!   BREVDUVA_BENCH_SEED=<n>  (built with --features bench) fill the first account's empty Inbox with n messages
//! It prints `listening on http://127.0.0.1:<port>` once it answers.

use base64::Engine;

#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("brevduva-service: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), String> {
    let var = |n: &str| std::env::var(n).map_err(|_| format!("{n} is not set"));
    let data = var("BREVDUVA_DATA")?;
    let key = base64::engine::general_purpose::STANDARD
        .decode(var("BREVDUVA_KEY")?.trim())
        .ok()
        .and_then(|k| <[u8; 32]>::try_from(k).ok())
        .ok_or("BREVDUVA_KEY must be 32 bytes, base64")?;
    // SAFETY: nothing else runs yet; the key and token are not left for anything the service starts
    unsafe {
        std::env::remove_var("BREVDUVA_KEY");
    }
    let token = std::env::var("BREVDUVA_TOKEN").ok().filter(|t| !t.is_empty());
    unsafe {
        std::env::remove_var("BREVDUVA_TOKEN");
    }
    if token.as_ref().is_some_and(|t| t.len() < 32) {
        return Err("BREVDUVA_TOKEN must be at least 32 characters".into());
    }
    let port: u16 = std::env::var("BREVDUVA_PORT")
        .ok()
        .map(|p| p.parse().map_err(|_| "BREVDUVA_PORT is not a port"))
        .transpose()?
        .unwrap_or(0);
    let core = brevduva_core::Core::open(std::path::Path::new(&data), key).await.map_err(|e| e.to_string())?;
    #[cfg(feature = "bench")]
    if let Some(n) = std::env::var("BREVDUVA_BENCH_SEED").ok().and_then(|v| v.parse::<u32>().ok()) {
        eprintln!("brevduva: bench: {}", core.bench_seed(n).await.map_err(|e| e.to_string())?);
    }
    // IDLE and the background cycle, as in the app (BREVDUVA_NO_BACKGROUND=1 leaves them off)
    if std::env::var("BREVDUVA_NO_BACKGROUND").ok().as_deref() != Some("1") {
        core.start_background();
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.map_err(|e| e.to_string())?;
    println!("listening on http://{}", listener.local_addr().map_err(|e| e.to_string())?);
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    brevduva_http::serve(listener, brevduva_http::router(core, token), stop).await.map_err(|e| e.to_string())
}
