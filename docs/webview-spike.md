# Webview spike: findings

Phase 0 step 3 of [rust-tauri-plan.md](rust-tauri-plan.md): does the current UI look and run as well in the system
webview as in Electron? The spike is in [`src-tauri/`](../src-tauri).

## What the spike is

- A Tauri 2.13 app (`src-tauri/src/main.rs`) that opens the window on a splash page, with the page's header as the title
  bar on a Mac (overlay title bar, traffic lights at 20,19, sidebar vibrancy).
- [`legacy/backend.mjs`](../src-tauri/legacy/backend.mjs) starts the bundled PostgreSQL and NCMail's service, the way
  `src/main.ts` does, in a data folder of its own: `~/Library/Application Support/Brevduva (tauri spike)`, never the
  installed app's folder. It stops both cleanly when its stdin closes, so they stop when the app quits *or* is killed.
- [`src/proxy.rs`](../src-tauri/src/proxy.rs), a loopback proxy that adds the service's token. A system webview has no
  equivalent of Electron's `onBeforeSendHeaders`. Only the window can use it (a secret cookie, HttpOnly,
  SameSite=Strict), and bodies stream both ways (uploads, the event stream).
- [`src/bridge.js`](../src-tauri/src/bridge.js): `window.ncmailDesktop` (since renamed `window.brevduvaDesktop`) for the page, the same shape as
  `src/preload.ts`, backed by Tauri commands and events.
- Menus: Settings (Cmd+,), New Message (Cmd+N), View > Mail/Calendar/Contacts (Cmd+1/2/3), Reload, Developer Tools.
- **Compose in a window of its own:** `window.open` from the page gets a Tauri window made with the opener's webview
  settings (`on_new_window` + `window_features`), so it shares `localStorage` and `BroadcastChannel` with the main window,
  which `popout.ts` needs. Other addresses open in the browser.
- **The look:** `setNativeLook` saves `nativeLook` in `config.json` (the same key as `src/main.ts`) and turns the Mac
  window's translucent sidebar on or off on the open window.
- **Downloads:** `on_download` asks where to save (a native dialog, `rfd`), starting in Downloads with the file's own
  name, like `will-download` in `src/main.ts`. Only the app's own downloads (and `blob:`/`data:`) are allowed.
- **`mailto:`** links in the page are parsed like `openMailto` in `src/main.ts`: several addresses, subject, body, the
  same length limits.
- **Spelling is checked as you type** (macOS): `WebContinuousSpellCheckingEnabled` is turned on unless the user has
  chosen otherwise.
- **The menu bar icon (tray), as in 0.11.3:** [`src/menubar.rs`](../src-tauri/src/menubar.rs) is a line-for-line port of
  `src/menubar.ts`, with the same tests (`cargo test`, 5 passing). [`src/tray.rs`](../src-tauri/src/tray.rs) draws it:
  the page's state (`setMenuBar`), the service's own unread count (from `/api/desktop/unread`, read every minute and on
  every event from the service's stream), a timer for the next change (a countdown minute, a meeting starting,
  midnight), the dock badge (the Windows taskbar overlay on Windows), and "Show in Menu Bar" ("Show in System Tray"
  elsewhere) saved as `menuBar` in `config.json`. It uses the same pictures, from `build/tray`.
- **The system accent colour** (macOS): `NSColor.controlAccentColor` in sRGB, in the window's native info, and sent
  again as `ncmail:accent` when it changes in System Settings ([`src/accent.rs`](../src-tauri/src/accent.rs)).
- **Notifications for new mail** ([`src/notify.rs`](../src-tauri/src/notify.rs)), as `refresh()` in `src/main.ts`:
  each time the unread count is read, the app asks the service (`POST /api/desktop/notifications`) what to announce,
  shows at most five and sums up the rest, withdraws the ones read since, and opens the message when one is clicked.
  On macOS it uses `UNUserNotificationCenter` directly (Tauri's notification plugin can't report clicks on desktop).
- **An app bundle of the spike** (macOS needs one for notifications): `cargo tauri build --debug --bundles app` makes
  `target/debug/bundle/macos/Brevduva Spike.app` (in the workspace's `target/`), with its own identifier (`io.github.martindahlswe.brevduva.spike`)
  so it never shares settings or notification permission with the real Brevduva. Opened from Finder it finds Node
  through nvm or Homebrew, as it gets no shell PATH.
- **A test hook for development builds:** `BREVDUVA_SPIKE_SCRIPT=<file.js>` runs a script in the main window each time
  the page is ready, and the script reports with `invoke("spike_log", …)`. WKWebView has no WebDriver, so this stands
  in for it. `invoke("spike_menu", { id })` picks a menu item through the same handler as a click, and
  `BREVDUVA_SPIKE_DOWNLOADS=<folder>` saves downloads without asking. Release builds have none of this. Checks live in
  [`src-tauri/checks/`](../src-tauri/checks).

## Run it

```bash
node scripts/build.mjs
```

```bash
node src-tauri/legacy/build.mjs
```

```bash
cd src-tauri && cargo run
```

To run a check (in `src-tauri/`):

```bash
BREVDUVA_SPIKE_SCRIPT=checks/popout-and-look.js cargo run
```

```bash
BREVDUVA_SPIKE_DOWNLOADS=/tmp/spike-downloads BREVDUVA_SPIKE_SCRIPT=checks/download-and-spelling.js cargo run
```

```bash
BREVDUVA_SPIKE_SCRIPT=checks/tray-and-accent.js cargo run
```

```bash
cargo tauri build --debug --bundles app
```

The heavy screens, in both shells (the data folder goes in the scratch directory of your choice):

```bash
node legacy/build.mjs && node legacy/dist/seed.mjs "/tmp/bench/seeded/Brevduva (development)"
```

```bash
cargo build --release --features bench && node checks/bench-heavy.mjs /tmp/bench 3
```

```bash
node checks/bench-heavy.mjs /tmp/bench 3 calendar-and-compose.js
```

```bash
node checks/capture-themes.mjs /tmp/bench
```

```bash
open -n --env BREVDUVA_SPIKE_SCRIPT=$PWD/checks/notifications.js "../target/debug/bundle/macos/Brevduva Spike.app"
```

`node` must be on the PATH (or set `BREVDUVA_NODE`). To try it with real mail, add an account in the spike window, or
point `BREVDUVA_SPIKE_DATA` at a **copy** of a data folder. Never point it at the real one while Brevduva runs.

### Linux

In Docker (Docker Desktop is enough; the image has WebKitGTK, Rust, Node, PostgreSQL and Electron, and builds a
copy of what the spike needs into a volume):

```bash
src-tauri/linux/run.sh build                    # the image, then the spike, release with the bench hook
src-tauri/linux/run.sh seed                     # 50,000 messages and the calendar, into the volume
src-tauri/linux/run.sh tauri heavy-screens.js   # one check through bench-heavy.mjs (also: electron)
src-tauri/linux/run.sh themes                   # every theme pictured, into /work/bench/shots in the volume
```

### Windows

On Windows 11 (an ARM64 VM in UTM was used): Node, Rust, the C++ Build Tools (the ARM64 or x64 compiler and a
Windows SDK) and Electron 45 for comparison. Unpack the repository's `package.json`, `build`, `dist`, `src-tauri` and
`ncmail/apps/web/dist`, install `@embedded-postgres/windows-x64` into its `node_modules` (on ARM64 also copied as
`windows-arm64`: it runs emulated), then as the signed-in user, not as SYSTEM (PostgreSQL refuses to run as SYSTEM, and
windows don't show from session 0):

```powershell
cargo build --release --features bench                       # in src-tauri
node src-tauri\legacy\dist\seed.mjs C:\bench\seeded\"Brevduva (development)" 50000
$env:BREVDUVA_NODE = (Get-Command node).Source; $env:BENCH_ELECTRON = "<electron>\electron.exe"
node src-tauri\checks\bench-heavy.mjs C:\bench 2 heavy-screens.js
```

## Findings so far (macOS, Apple silicon, 9 December 2026)

| Check | Result |
| --- | --- |
| The UI loads and runs in WKWebView | ✅ All assets and API calls through the proxy (30× 200, 1× 304) |
| Header as title bar: traffic lights, Brevduva icon and name | ✅ The bridge's `native` info is picked up by the UI as under Electron |
| First-run Settings (Add an account) | ✅ Looks the same as Electron at a glance; a pixel comparison needs the Phase 0 baselines |
| Stopping | ✅ PostgreSQL shuts down cleanly when the app quits, and when it's killed (within 2 s) |
| Shell size | **11 MB** release binary, against **253 MB** for Electron.app alone (both before PostgreSQL and Node) |
| The page's requests to the app (`ready`, Talk, look, menu bar) | ✅ After declaring them (see 5 below) |
| Compose in a window of its own | ✅ `window.open` returns a real window; the message is handed over through `localStorage` + `BroadcastChannel` and shows in it, with the traffic lights over its own header |
| macOS theme and translucent sidebar | ✅ The theme switches, the page calls `setNativeLook(true)`, it is saved, and the sidebar turns translucent |
| Downloads | ✅ A same-origin link answered with `Content-Disposition: attachment` is saved as a download (file checked on disk), and the page stays where it was |
| Menu → page | ✅ View > Mail and File > New Message reach the page as `ncmail:navigate` (see 7 below for why New Message opens nothing) |
| `mailto:` links | ✅ Two addresses, subject and body arrive in the composer |
| Spelling as you type | ✅ After turning it on (see 8 below): misspelled words get WebKit's red underline in the composer |
| Accent colour | ✅ The page gets the system's accent (`#007aff` here) and applies it as `--system-accent` |
| Menu bar icon | ✅ The page's own state arrives on load (NCMail 0.11.3 calls `setMenuBar`). With a meeting in 12 minutes the title is "Weekly standup in 12 min", and the menu matches the Electron tests line for line. Picking "Join Meeting" sends the page `{"kind":"join","id":"e1"}` |
| Notifications | ✅ From the app bundle a banner appears, and clicking it brings the window up and sends the page `{"message":"spike-test-1"}`, as Electron's click does |
| Memory | ✅ Shell and webview together: **119 MB** median for Tauri against **419 MB** for Electron (three runs each, fresh data folder, same screen, measured as Activity Monitor does after 30 s). Both GPU processes vary by 100–250 MB between runs, so this is rough. The backend (Node and PostgreSQL) is the same in both and isn't counted |
| App size | ✅ 8.2 MB for the spike's release bundle, against 405 MB for Brevduva 0.11.3 (which also carries PostgreSQL and the service) |
| Start-up | ✅ Launch to the first rows of a 50,000-message Inbox: **1.1 s** with Tauri, **1.4 s** with Electron (three runs each, release build against Electron's development build). After the page starts loading, the rows show in ~100 ms in WKWebView against ~200 ms in Chromium |
| Mail list, 50,000 messages | ✅ Both draw at the display's 100 frames a second with a median frame of 10 ms, in steady scrolling (120 px a frame) and in fast scrolling (1,500 px a frame, loading pages as it goes, down to row ~17,000). Jumping to the end of the loaded rows draws in 30 ms (Tauri) and 20–60 ms (Electron). Electron's fast scroll stalled twice (one frame of 29 s, one of 4.7 s); see 13 |
| Reader, 478 KB HTML newsletter | ✅ Loaded and drawn ~100–165 ms after the click in both (one Tauri run 19 ms, the body already parsed), and its 400 stories scroll at 10 ms a frame with no slow frames in either |
| Calendar, 303 events this week (2,703 in all) | ✅ The same in both (three runs each): the week view draws its 300 events ~390 ms after clicking Calendar, the month view in ~90 ms, the day view in 13–22 ms, and the week's hours scroll at 10 ms a frame |
| Composer | ✅ The editor is ready ~340 ms after New message in both (it loads on demand). Typing 300 characters: 10 ms median per keystroke in both, with a worst keystroke of ~33 ms in WebKit against ~15 ms in Chromium. Pasting 140 KB of HTML: ~68 ms against ~53 ms. Three dropped 2 MB files: shown and uploaded in ~10 ms on an empty message in both, but see 14 for a long message |
| Themes, side by side | ✅ All ten themes (light, dark, macOS, GNOME, KDE, Denim, Sapphire, Quartz, Indigo, Onyx) on the seeded mailbox with the newsletter open, pictured by each engine: 2.7–4.7% of pixels differ, nearly all of it text. The layout, colours, icons, the reader and the macOS theme's see-through sidebar match. Two differences, both fixable in Brevduva's own UI: see 16 |
| IME (Japanese, Chinese, dead keys) | ✅ Checked by hand on macOS (9 December 2026): Japanese (Romaji), Chinese (Pinyin) and Swedish dead keys in the message text, subject, recipients and search box all work |

Things learnt while building it:

1. **No redirect after setting the cookie.** The first navigation comes from the `tauri://` splash page, so WebKit
   treats the request after a redirect as cross-site and leaves the SameSite=Strict cookie off it. The proxy answers
   with a tiny same-origin page that moves on to `/` instead.
2. **Node 26 runs TypeScript only by stripping types**, and can't run `src/postgres.ts` (it uses parameter properties).
   The helper is bundled with esbuild (`legacy/build.mjs`).
3. **An ncmail bug, not the spike's:** PostgreSQL logs `could not identify an equality operator for type json` for
   `select distinct … row_to_json(a.*) … from pending_dav_changes`. `distinct` can't compare `json`. It fails on every
   start where that query runs, under Electron too. Worth fixing in ncmail (`jsonb`, or `distinct on (c.id)`).
4. `/api/mail-presets` answers 403 in desktop mode. That's expected (admin presets), and the same under Electron.
5. **Tauri refuses the app's own commands to a remote page unless they're declared.** The page is on the loopback
   proxy, which is a "remote" origin to Tauri, and every `invoke` failed with "not allowed. Plugin not found" until the
   commands were listed in `build.rs` (`AppManifest::commands`) and granted one by one in `capabilities/default.json`.
   Nothing showed in the UI, because the page treats the bridge as optional. Phase 1 should have a check that fails
   when a bridge call is refused.
6. **The page's CSP (`script-src 'self'`) holds in the compose window too.** Good for security. It also means the
   test hook's scripts run only in the main window (`eval`), and talk to other windows through the page's own channels.

7. **File > New Message (Cmd+N) has never opened a composer, under Electron either.** The menu sends `{compose: ""}`,
   and `App.tsx` (`else if (open?.compose)`) ignores an empty string. That line goes back to NCMail 0.1.0. It's a fix in
   ncmail (`open?.compose !== undefined`), not in the shell.
8. **WKWebView doesn't check spelling as you type until the app says so.** It follows the app's
   `WebContinuousSpellCheckingEnabled` default, which is unset (off) in a new app. The spike sets it, only when the user
   hasn't chosen, before the first webview is made.
9. **The right-click menu is WebKit's own on macOS** (spelling suggestions, Look Up, Copy Link, Cut/Copy/Paste). That's
   more native than the menu Electron needed to have built. It wasn't opened here, because this session can't
   right-click. On Windows (WebView2) and Linux (WebKitGTK), the default menus have Back, Reload and Save Page, and
   need trimming: WebView2's `ContextMenuRequested`, and WebKitGTK's `context-menu` signal through `with_webview`.

10. **On a full menu bar the new item is out of sight.** The item is there (macOS reports its place and width, and the
    width grows with the title), but on this Mac it sits behind the menu bar's "«", like any app's newest item. Worth
    knowing when someone says the icon is missing. It's not something Tauri does differently.
11. **A Tauri menu item can't be bold**, so "Join Meeting" is plain, where Electron's is bold. Small, but a visible
    difference in the tray menu.

12. **Notifications need a signed app bundle on macOS.** From the bare binary `UNUserNotificationCenter` throws (there's
    no bundle identifier), so the spike shows none there and says so. From a bundle signed only by the linker, macOS
    refuses with `UNErrorDomain 1` ("not allowed") and never asks. Ad-hoc signing the whole bundle
    (`bundle.macOS.signingIdentity: "-"`) is enough for a local build. Releases are signed and notarised anyway. Once
    refused, turning notifications on in System Settings takes effect only when the app restarts.

13. **The heavy-screen numbers come from a seeded data folder, not a mail server.** `legacy/seed.mjs` fills a data folder
    with 50,000 messages and a 478 KB newsletter through NCMail's own schema and encryption, read only; the account
    points at a closed port. `checks/bench-heavy.mjs` runs `checks/heavy-screens.js` in both shells on fresh copies of
    it: in Tauri through the test hook (release build with `--features bench`), in Electron over the DevTools protocol.
    Electron's two long stalls in the fast scroll weren't looked into: they may be Chromium pausing frames while its
    window was covered, rather than the list itself. Worth a rerun with the window kept in front before quoting them.

14. **WebKit is slow to lay out a very long message in the composer.** After three 140 KB tables were pasted in, adding
    the attachment row for a dropped file took ~790 ms in WebKit against ~20 ms in Chromium (in every run). On an
    empty message the same drop takes 11 ms against 5 ms, and the upload itself is 10–20 ms in both, proxy included
    (`checks/upload-probe.js`). Rare in real mail, but worth a look in phase 1 (for example `content-visibility` on
    the editor, or putting the attachment list where it doesn't move the editor).
15. **Timings need the window in front.** WebKit and Chromium both stop drawing a covered window. Before the spike
    brought its window to the front in checks, two Tauri runs never finished, one waited 168 s, and a first big paste
    once measured 900 ms; none of that came back once the window was in front. Electron's long stalls in finding 13
    are most likely the same thing.

16. **Two visible differences between the engines, in every theme.** (a) Text set at `font-weight: 550` on the system
    font (buttons such as Reply, Sort, Dismiss and New message) is semibold in Chromium but regular in WebKit, which
    doesn't draw that in-between weight; setting those to 600 (or 500) makes the two agree. *Rechecked on 9 December
    2026 (macOS 27.2): no longer so.* Both engines draw the system font at every weight alike (the same text measures
    280.23 px at 550 in WebKit and 280.27 px in Chromium, and 283.2 px at 600 in both), and the buttons look the same in
    the pictures, so the CSS stays as it is. (b) Dates read "Dec 9,
    2026 at 12:17 PM" in WebKit and "Dec 9, 2026, 12:17 PM" in Chromium: each engine brings its own date-formatting
    data to `Intl`. Checked across every shape the UI uses (9 December 2026): three differ, all in English, and
    `ui/src/format.ts` now gives Chromium's words in both: the day heads "9 Wed" (WebKit "Wed 9"), a date with a time
    joined by a comma (WebKit " at "), and 24-hour ranges without spaces ("14:05–15:30"). (A region given in the locale,
    such as `en-US-u-rg-sezzzz`, doesn't change WebKit's output.) Pictures: `checks/capture-themes.mjs` takes them (each engine photographs its own page, so no
    screen-recording permission is needed; the window frame isn't in them), `checks/compare-shots.swift` puts each
    pair side by side and counts the differing pixels. Tauri is on the left, Electron on the right. WebKit's own snapshot
    draws form controls as in an inactive window (grey checkboxes instead of their accent colour) and leaves out
    `backdrop-filter`; a picture of the real window shows both as Electron does.

17. **Linux (WebKitGTK 2.54 on Debian 13, arm64): it works, and keeps up with Electron.** The spike builds unchanged
    (four "unused" warnings for the macOS-only parts) and runs in a Docker container on a virtual X display with
    software rendering, Electron 45 beside it under the same conditions (`linux/run.sh`; see "Linux" below). One run
    each through the same driver:

    | | Tauri (WebKitGTK) | Electron (Chromium) |
    | --- | --- | --- |
    | Launch to the first rows of 50,000 messages | 1.3 s | 1.1 s |
    | Mail list, steady and fast scrolling | 60 fps, median 17 ms, 0 and 4 slow frames | 60 fps, median 16.7 ms, no slow frames |
    | Jump 11,000 rows down | 34 ms | 49 ms |
    | Reader, 478 KB newsletter | drawn by 213 ms (292 ms in an earlier run), scrolls with 1 slow frame | 242 ms, 5 slow frames |
    | Calendar week / month / day | 546 / 97 / 21 ms | 395 / 90 / 22 ms |
    | Composer ready, typing (median, worst) | 345–938 ms; 17, 25 ms | 340 ms; 16, 21 ms |
    | 140 KB paste; three dropped 2 MB files | 92 ms; 34 ms | 61 ms; 27 ms |

    All ten themes draw correctly; the GNOME and KDE themes look right. The window shows GTK's own menu bar (File,
    Edit, View, Window) above the page, where Electron hides it (`autoHideMenuBar`, Alt shows it): phase 1 hides it
    too, or draws the menu in the GNOME/KDE header. Not covered in a container: GPU rendering, the tray icon and
    notifications (no desktop session), memory (the GPU-less numbers wouldn't say much), the accent colour from GNOME
    and KDE, and x86-64.

18. **Windows 11 on ARM64 (WebView2 158, in a UTM VM): it works, and matches Electron.** The spike builds unchanged
    (10 MB, 7½ minutes in the VM). PostgreSQL only exists for x64 Windows, so in the VM it runs under Windows' x64
    emulation (a copy of `windows-x64` named `windows-arm64`), which makes the first start slow in both shells. Same
    driver, same seeded data, two runs each:

    | | Tauri (WebView2) | Electron (Chromium) |
    | --- | --- | --- |
    | Launch to the first rows of 50,000 messages | 5.4, 3.2 s | 4.6, 3.0 s |
    | Mail list, steady and fast scrolling | 64 fps, median 15.6 ms, 0–1 slow frames | the same |
    | Jump 10,600 rows down | 7–44 ms | 30–47 ms |
    | Reader, 478 KB newsletter | drawn by 228–330 ms, no slow frames | 271–282 ms, no slow frames |
    | Calendar week / month / day | 459 / 140 / 24 ms | 463 / 124 / 17 ms |
    | Composer ready, typing (median, worst) | 369 ms; 15.5, 27 ms | 368 ms; 15.7, 41 ms |
    | 140 KB paste; three dropped 2 MB files | 82 ms; 118 ms | 103 ms; 90 ms |
    | Memory, idle on the inbox after 30 s (shell + webview, private working set) | **78–100 MB** | **150–164 MB** |

    WebView2 is Chromium, so the page draws as in Electron (one screenshot each, light theme: the same). Three things
    for phase 1: (a) Node, a console program, opened a console window of its own when the window-only app started it;
    fixed with `CREATE_NO_WINDOW` (`main.rs`). (b) The window's title stays "Brevduva", where Electron's follows the
    page's title ("(2001) Mail", with the unread count): Tauri doesn't pass `document.title` on by itself. (c) The
    window menu has no Help menu yet. Not covered: x64 Windows (expected the same: WebView2 is one engine on both),
    the taskbar badge, tray and notifications, and the themes side by side.

## Decision

**Go** (9 December 2026): Tauri on macOS, Windows and Linux. Every system matched Electron on the heavy screens, the
themes draw the same, and memory is lower (findings 13–18). The open items below are checked during phase 1.

## Still to check (during phase 1)

- [x] The mail list with 50,000 messages and a heavy HTML newsletter (seeded, see 13)
- [x] The calendar's week, month and day views with many events, and the composer: typing, paste, dropped files
- [x] Typing with an input method (IME), by hand, on macOS
- [x] Every theme side by side with Electron (16); the macOS, GNOME and KDE themes' dark variants follow the system
      setting and weren't switched
- [ ] The keyboard shortcuts themselves (Cmd+1/2/3, Cmd+N, Cmd+,): the menu items reach the page, but a keystroke
      hasn't been sent
- [ ] Right-click on a misspelled word: WebKit's own menu with suggestions (expected, not opened yet)
- [ ] Sending from a compose window and the "Sending…" toast in the main window (needs an account)
- [ ] The save dialog by hand (the check saves without asking), and a real attachment once an account is added
- [ ] The menu bar icon seen and clicked by hand, the dock badge with real unread mail, and a change of accent colour
      while the app runs
- [ ] Notifications from real new mail, and withdrawn once read
- [x] Linux (WebKitGTK): builds unchanged, the heavy screens keep up with Electron, every theme draws (17)
- [ ] Linux on a real GNOME and KDE desktop: tray icon, notifications, accent colour, GPU rendering, memory
- [x] Windows (WebView2, ARM64): builds unchanged, keeps up with Electron at about half the memory (18)
- [ ] Windows: the taskbar badge, tray icon and notifications, and the themes side by side
- [x] Cold start and scrolling frame times next to Electron (macOS)
