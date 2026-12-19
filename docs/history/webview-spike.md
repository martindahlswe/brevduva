# Webview spike: findings

> **History.** The spike that decided the move to Tauri (December 2026). Code comments cite its finding numbers, so
> keep them. How to run the window checks today is in [../testing.md](../testing.md).

Before moving to Tauri ([rust-tauri-plan.md](rust-tauri-plan.md)), the 0.11 UI was run in each system's own web view
and measured against Electron: WKWebView on macOS, WebView2 on Windows, WebKitGTK on Linux. The spike grew into the
app's shell in `src-tauri/`, and its checks are still in [`src-tauri/checks/`](../../src-tauri/checks).

## Decision

**Go** (9 December 2026), on all three systems. Every system kept up with Electron on the heavy screens, the themes drew
the same, and memory was about half.

| Measure | Tauri | Electron |
| --- | --- | --- |
| Shell size (macOS, release binary) | 11 MB | 253 MB |
| Memory, shell and web view (macOS) | 119 MB | 419 MB |
| Memory, idle on the Inbox (Windows) | 78–100 MB | 150–164 MB |
| Launch to first rows of 50,000 messages (macOS) | 1.1 s | 1.4 s |
| Scrolling 50,000 messages | display rate on all three | the same |

## Running the checks

A debug build, or a release build with `--features bench`, runs the script named in `BREVDUVA_SPIKE_SCRIPT` in the
window each time the page is ready. This stands in for WebDriver, which WKWebView doesn't have. Other hooks:
`BREVDUVA_SPIKE_DATA` points the app at a data folder of its own (only ever a **copy** of a real one), and
`BREVDUVA_SPIKE_DOWNLOADS` saves downloads without asking. From `src-tauri/`:

```bash
BREVDUVA_SPIKE_SCRIPT=checks/popout-and-look.js cargo run
```

The heavy screens, on a seeded data folder. The seeding scripts (`legacy/build.mjs`, `legacy/seed.mjs`) are no longer
in the repository, so the first line below no longer runs; it is kept as a record of how the numbers were made:

```bash
node legacy/build.mjs && node legacy/dist/seed.mjs "/tmp/bench/seeded/Brevduva (development)"
cargo build --release --features bench && node checks/bench-heavy.mjs /tmp/bench 3
node checks/capture-themes.mjs /tmp/bench
```

On Linux the same runs in Docker, with WebKitGTK on a virtual display (`src-tauri/linux/run.sh`; its first lines list
the commands, for example `run.sh build`, `run.sh seed`, `run.sh run heavy-screens.js`, `run.sh themes`).

## Findings

Numbered as code comments cite them.

1. The first navigation comes from the `tauri://` splash page, so a redirect after setting a SameSite=Strict cookie
   loses the cookie in WebKit.
2. Node runs TypeScript only by stripping types, so the launcher's helpers were bundled with esbuild (`legacy/build.mjs`).
3. A PostgreSQL error in NCMail (`distinct` on a `json` column); not the spike's.
4. `/api/mail-presets` answers 403 in desktop mode, as under Electron.
5. Tauri refuses the app's own commands to a page it sees as remote unless they are declared (`build.rs`) and granted
   (`capabilities/`). The page treats the bridge as optional, so nothing showed.
6. The page's CSP (`script-src 'self'`) holds in every window, so test scripts talk to other windows through the page's
   own channels.
7. File > New Message never opened a composer, under Electron either: an NCMail bug, since fixed in `ui/`.
8. WKWebView doesn't check spelling as you type until the app turns it on; the shell does, unless the user chose.
9. The right-click menu is the web view's own; on Windows and Linux it is trimmed to Electron's items.
10. On a full macOS menu bar a new tray item sits out of sight, like any app's newest item.
11. A Tauri menu item can't be bold.
12. Notifications on macOS need a signed app bundle; ad hoc signing is enough.
13. The heavy-screen numbers come from a seeded data folder (`legacy/seed.mjs`), not a mail server.
14. WebKit is slow to lay out a very long message in the composer: adding an attachment row under 420 KB of pasted
    tables took ~790 ms, against ~20 ms in Chromium. Rare in real mail.
15. Timings need the window in front: both engines stop drawing a covered window.
16. Two differences between engines: (a) `font-weight: 550` looked different at first, but drew the same on recheck;
    (b) `Intl` date formats differ in English, so `ui/src/format.ts` gives Chromium's wording in both.
17. Linux (WebKitGTK 2.54, Debian 13): builds unchanged and keeps up with Electron; all ten themes draw correctly.
18. Windows 11 on ARM64 (WebView2): builds unchanged, matches Electron at about half the memory.
