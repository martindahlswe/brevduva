//! The Tauri adapter: brevduva-core as Tauri commands and event channels, replacing the HTTP adapter route by route
//! (`ui/src/api.ts` picks `invoke` for a route that has a command, `fetch` for the rest).
