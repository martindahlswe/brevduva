import { app, BrowserWindow, Menu, Tray, clipboard, nativeImage, Notification, dialog, ipcMain, nativeTheme, safeStorage, session, shell, systemPreferences, utilityProcess, type BrowserWindowConstructorOptions, type MenuItemConstructorOptions, type UtilityProcess, type WebContents } from "electron";
import { appendFileSync, existsSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { certSource, syncCertStore } from "./certstore.ts";
import { Postgres, freePort } from "./postgres.ts";
import { linuxAccent, watchLinuxAccent } from "./linuxlook.ts";
import { LEGACY_NAME, legacyKeyDone, legacyKeyPending, moveLegacyData, readLegacyKey } from "./migrate.ts";
import { detectTalkApps, openTalk, talkUrl, type TalkApp } from "./talk.ts";
import { createUpdater, type Updater } from "./updater.ts";
import { countName, menuBarView, parseMenuBarState, type MenuBarAction, type MenuBarState } from "./menubar.ts";
import { changelogSection, changesUrl, highlights, justUpdated, manualDownload, noticeFor, noticeKey, previousVersion, type Notice } from "./notice.ts";

/** This version's section of CHANGELOG.md, put in by scripts/build.mjs: the lines shown after updating to it. */
declare const BREVDUVA_CHANGES: string;
declare const BREVDUVA_ICON: string;

/**
 * Brevduva: NCMail on the desktop. Everything runs on this computer and only for this user:
 *  - a private PostgreSQL (the searchable copy of the mail headers), reachable only through a socket in the app's data folder;
 *  - the NCMail service in single-user mode, in a child process, on a loopback port, answering only requests that carry a
 *    random token handed to it at start (the window adds it to its own requests);
 *  - the NCMail web app in a window, with the dock badge, notifications for new mail and mailto: links on top.
 * Mail passwords are encrypted with a key kept in the system keychain (Electron's safeStorage).
 */

const APP_NAME = "Brevduva";
app.setName(APP_NAME);
const DEV = app.isPackaged ? "" : " (development)";
// Development builds can be pointed at another folder (tests, trying out the move from NCMail without touching yours)
const APP_DATA = (!app.isPackaged && process.env.BREVDUVA_DATA_ROOT) || app.getPath("appData");
app.setPath("userData", join(APP_DATA, `${APP_NAME}${DEV}`));
const DATA = app.getPath("userData");
// The app was called NCMail before: its data folder ("NCMail Desktop") is moved here on the first start (see migrate.ts)
let moved: string | null = null;
let moveError: Error | null = null;
try { moved = moveLegacyData(join(APP_DATA, `${LEGACY_NAME} Desktop${DEV}`), DATA); } catch (e) { moveError = e as Error; }
const LOGS = join(DATA, "logs");
mkdirSync(LOGS, { recursive: true });

// ---- logging: the service's and PostgreSQL's output go to files in the logs folder (Help > Open Logs Folder) ----
function logger(file: string) {
  const path = join(LOGS, file);
  try { if (statSync(path).size > 10 * 1024 * 1024) renameSync(path, `${path}.1`); } catch { /* no file yet */ }
  return (line: string) => { try { appendFileSync(path, `${new Date().toISOString()} ${line.replace(/\n+$/, "")}\n`); } catch { /* disk full: nothing to do */ } };
}
const log = logger("desktop.log");
const pgLog = logger("postgres.log");
const apiLog = logger("service.log");

// ---- settings kept between starts ----
type Config = { port?: number; bounds?: { x?: number; y?: number; width: number; height: number; maximized?: boolean }; talkApp?: TalkApp; nativeLook?: boolean; autoUpdate?: boolean; menuBar?: boolean; lastVersion?: string };
const CONFIG = join(DATA, "config.json");
const config: Config = (() => { try { return JSON.parse(readFileSync(CONFIG, "utf8")); } catch { return {}; } })();
const saveConfig = () => { try { writeFileSync(CONFIG, JSON.stringify(config, null, 2)); } catch (e) { log(`could not save settings: ${e}`); } };

// ---- where the bundled parts are: in the app's resources when packaged, in the build output and node_modules otherwise ----
const RES = app.isPackaged ? process.resourcesPath : join(__dirname, "..");
const API_ENTRY = app.isPackaged ? join(RES, "service", "server.mjs") : join(__dirname, "service", "server.mjs");
const WEB_DIST = app.isPackaged ? join(RES, "web") : join(__dirname, "..", "ui", "dist");
function postgresBin(): string {
  if (app.isPackaged) return join(RES, "postgres", "bin");
  const plat = process.platform === "win32" ? "windows" : process.platform;
  const pkg = `@embedded-postgres/${plat}-${process.arch}`;
  try { return join(dirname(require.resolve(pkg, { paths: [join(__dirname, "..")] })), "..", "native", "bin"); } // its exports hide package.json
  catch { throw new Error(`The PostgreSQL binaries for this computer (${pkg}) are not installed. Run pnpm install.`); }
}

/** The key that encrypts stored mail passwords and cached mail: made once, kept in the system keychain. */
async function secretKey(): Promise<string> {
  const enc = join(DATA, "secret-key.enc");
  const plain = join(DATA, "secret-key");
  if (existsSync(enc) && legacyKeyPending(DATA) && process.platform === "darwin") {
    // made by NCMail: encrypted with its keychain item, which macOS lets Brevduva read once the user allows it
    let key: string;
    try { key = checkKey(readLegacyKey(DATA), enc); }
    catch (e) {
      // security(1) exits with 44 when there is no such item: then allowing access cannot help
      if ((e as { status?: number }).status === 44) throw new Error(`The keychain has no "${LEGACY_NAME} Safe Storage" item, which holds the key to the passwords ${LEGACY_NAME} stored. To start over, quit Brevduva and move secret-key.enc and keychain-from out of the data folder (Help > Show Data Folder); your accounts then ask for their passwords again.`);
      throw new Error(`The key ${LEGACY_NAME} kept in the keychain could not be read (${(e as Error).message.split("\n")[0]}). Start Brevduva again and choose Allow when macOS asks about "${LEGACY_NAME} Safe Storage".`);
    }
    writeFileSync(enc, await safeStorage.encryptStringAsync(key), { mode: 0o600 });
    legacyKeyDone(DATA);
    log(`moved the key over from the "${LEGACY_NAME} Safe Storage" keychain item`);
    return key;
  }
  if (existsSync(enc)) {
    try {
      const { result, shouldReEncrypt } = await safeStorage.decryptStringAsync(readFileSync(enc));
      if (shouldReEncrypt) writeFileSync(enc, await safeStorage.encryptStringAsync(result), { mode: 0o600 });
      const key = checkKey(result, enc);
      legacyKeyDone(DATA); // (Windows: the key moved over with the data folder)
      return key;
    } catch (e) { throw new Error(`The app's key could not be read from the system keychain (${(e as Error).message}). Allow Brevduva to use the keychain and start it again.`); }
  }
  if (existsSync(plain)) return checkKey(readFileSync(plain, "utf8").trim(), plain);
  const key = randomBytes(32).toString("base64");
  if (await safeStorage.isAsyncEncryptionAvailable()) writeFileSync(enc, await safeStorage.encryptStringAsync(key), { mode: 0o600 });
  else { writeFileSync(plain, key, { mode: 0o600 }); log("no system keychain: the key is kept in a file only this user can read"); }
  return key;
}

function checkKey(key: string, file: string): string {
  if (Buffer.from(key, "base64").length !== 32) throw new Error(`${file} does not hold a key this app made. Move it away to start over (stored mail passwords then have to be entered again).`);
  return key;
}

/** The PostgreSQL socket folder: in the data folder, unless its path is too long for a Unix socket (about 100 bytes). */
function socketDir(): string {
  const inData = join(DATA, "run");
  if (Buffer.byteLength(join(inData, ".s.PGSQL.5432")) < 100) return inData;
  return join(tmpdir(), `brevduva-${process.getuid?.() ?? "user"}`);
}

// ---- people's certificates the computer keeps (keychain, certificate store): signatures made with them are trusted ----
const TRUSTED_CERTS = join(DATA, "trusted-certs.pem");
let certsReadAt = 0;
/** Reads them again (at start, every ten minutes, and when the window comes to the front after a minute or more). */
function refreshCerts() {
  if (Date.now() - certsReadAt < 60_000) return;
  certsReadAt = Date.now();
  syncCertStore(TRUSTED_CERTS).then((n) => { if (n !== null) log(`${n} certificates from ${certSource}`); }).catch((e) => log(`could not read ${certSource}: ${(e as Error).message.split("\n")[0]}`));
}

// ---- state ----
const TOKEN = randomBytes(32).toString("base64url");
let pgServer: Postgres | null = null;
let service: UtilityProcess | null = null;
let origin = "";
let win: BrowserWindow | null = null;
let quitting = false;
let rendererReady = false;
const pendingNav: unknown[] = [];

// ---- one copy of the app at a time; a second start (or a mailto: link on Windows and Linux) goes to the first ----
if (!app.requestSingleInstanceLock()) {
  app.quit();
} else {
  app.on("second-instance", (_e, argv) => {
    const link = argv.find((a) => a.toLowerCase().startsWith("mailto:"));
    if (link) openMailto(link);
    showWindow();
  });
  app.on("open-url", (e, url) => { e.preventDefault(); if (url.toLowerCase().startsWith("mailto:")) openMailto(url); });
  const startLink = process.argv.find((a) => a.toLowerCase().startsWith("mailto:"));
  if (startLink) openMailto(startLink);
  app.whenReady().then(start).catch((e) => fatal(e));
}

async function start() {
  log(`starting ${APP_NAME} ${app.getVersion()} (${process.platform}-${process.arch})`);
  if (moveError) throw moveError;
  if (moved) log(moved);
  // the first start after an update says so once, with a few lines of what changed
  const previous = previousVersion(config);
  if (justUpdated(previous, app.getVersion())) {
    updated = { version: app.getVersion(), highlights: highlights(changelogSection(BREVDUVA_CHANGES, app.getVersion()) || BREVDUVA_CHANGES) };
    log(`updated from ${previous === "0.0.0" ? "an earlier version" : previous} to ${app.getVersion()}`);
  }
  if (config.lastVersion !== app.getVersion()) { config.lastVersion = app.getVersion(); saveConfig(); }
  updater = createUpdater({
    log, auto: () => config.autoUpdate !== false,
    changed: () => { buildMenu(); pushNotice(); refreshTray(); },
    focused: () => !!win && win.isVisible() && win.isFocused(),
    reveal: () => { const n = currentNotice(true); if (n) dismissed.delete(noticeKey(n)); pushNotice(); showWindow(); },
  });
  buildMenu();
  createWindow();
  await win!.loadURL(splash("Starting Mail…"));

  // 1. the database
  pgServer = new Postgres({ binDir: postgresBin(), dataDir: join(DATA, "postgres"), socketDir: socketDir(), log: pgLog });
  await pgServer.init();
  await pgServer.start();
  await pgServer.ensureDatabase("ncmail");

  // 2. the mail service
  refreshCerts();
  setInterval(() => refreshCerts(), 10 * 60_000).unref();
  config.port = await freePort(config.port ?? 20000 + Math.floor(Math.random() * 30000));
  saveConfig(); // the same port next time keeps the page's address, and with it what the page remembers (layout, last folder)
  origin = `http://127.0.0.1:${config.port}`;
  await startService();

  // 3. the window: every request it makes to the service carries the token
  session.defaultSession.webRequest.onBeforeSendHeaders({ urls: [`${origin}/*`] }, (d, cb) => {
    d.requestHeaders["X-Brevduva-Desktop"] = TOKEN;
    cb({ requestHeaders: d.requestHeaders });
  });
  await win!.loadURL(`${origin}/`);
  watchMail();
  refreshTray();
}

async function startService(): Promise<void> {
  const env: Record<string, string> = {};
  for (const [k, v] of Object.entries(process.env)) if (v !== undefined && !/^(NCMAIL_|NEXTCLOUD_|SECRET_KEY|DATABASE_URL|API_|WEB_DIST|PG)/.test(k)) env[k] = v;
  Object.assign(env, {
    NODE_ENV: "production",
    DATABASE_URL: pgServer!.url("ncmail"),
    API_HOST: "127.0.0.1",
    API_PORT: String(config.port),
    SECRET_KEY: await secretKey(),
    NCMAIL_DESKTOP_TOKEN: TOKEN,
    NCMAIL_VERSION: app.getVersion(),
    // offline: the last month of mail in every folder can be read without a connection, and what was cached stays cached
    NCMAIL_OFFLINE_DAYS: "30",
    NCMAIL_BODY_CACHE_DAYS: "0",
    NCMAIL_OFFLINE_CHANGES: "1", // what you change offline is kept and made on the servers when they can be reached again
    NCMAIL_UPLOAD_DIR: join(DATA, "uploads"), // attachments being written, kept with the rest of the app's data
    NCMAIL_TRUSTED_CERTS: TRUSTED_CERTS, NCMAIL_TRUSTED_CERTS_SOURCE: certSource,
    WEB_DIST,
  });
  log(`starting the mail service on ${origin}`);
  const child = utilityProcess.fork(API_ENTRY, [], { env, stdio: "pipe", serviceName: "NCMail service" });
  service = child;
  const out = (b: Buffer) => { for (const l of b.toString().split("\n")) if (l.trim()) apiLog(l); };
  child.stdout?.on("data", out);
  child.stderr?.on("data", out);
  let up = false;
  child.on("exit", (code) => {
    service = null;
    log(`the mail service stopped (exit code ${code})`);
    if (quitting || !up) return;
    const choice = dialog.showMessageBoxSync({ type: "error", message: "The mail service stopped unexpectedly.", detail: `Details are in ${join(LOGS, "service.log")}.`, buttons: ["Restart", "Quit"], defaultId: 0 });
    if (choice === 0) startService().then(() => win?.reload()).catch(fatal); else app.quit();
  });
  // ready once it answers its health check
  await (async () => {
    const until = Date.now() + 120_000;
    while (Date.now() < until) {
      if (!service) throw new Error(`The mail service did not start. Details are in ${join(LOGS, "service.log")}.`);
      try {
        const r = await fetch(`${origin}/api/health`, { headers: { "x-brevduva-desktop": TOKEN } });
        if (r.ok) { up = true; log("the mail service is ready"); return; }
      } catch { /* not listening yet */ }
      await new Promise((r) => setTimeout(r, 200));
    }
    throw new Error(`The mail service did not answer in time. Details are in ${join(LOGS, "service.log")}.`);
  })();
}

// ---- the window ----
// ---- the window's title bar: on a Mac the page's header is the title bar in every theme (an inset title bar with the
// traffic lights over it, the app's icon and name after them), and the macOS theme adds a translucent sidebar, which can
// change on an open window. With the GNOME theme on Linux the page's header is the title bar (a header bar), with the
// window buttons over its end. (KDE windows keep the title bar KWin draws, which already is native.) ----
let winNative = false; // whether the open window was made with the page's header as its title bar (that cannot change on an open window)
const nativePlatform = process.platform === "darwin" || process.platform === "linux";
/** The platform's own look (the macOS or GNOME theme) is on. */
const wantLook = () => nativePlatform && !!config.nativeLook;
/** The page's header is the title bar: always on a Mac, with the GNOME theme on Linux. */
const wantNative = () => process.platform === "darwin" || wantLook();
/** The system's accent colour as #rrggbb (macOS, Windows, KDE Plasma, GNOME), or null. */
function accentColor(): string | null {
  if (process.platform === "linux") return linuxAccent();
  try { const c = systemPreferences.getAccentColor?.(); return c && /^[0-9a-f]{6}/i.test(c) ? `#${c.slice(0, 6)}` : null; } catch { return null; }
}
/** The GNOME header bar's window buttons, in the colours of the theme's content side (light or dark as the system is). */
const gnomeOverlay = () => nativeTheme.shouldUseDarkColors
  ? { color: "#1d1d20", symbolColor: "#ffffff", height: 47 }
  : { color: "#ffffff", symbolColor: "#313134", height: 47 };
/** The app's own pages opened from the page, such as a message being written in a window of its own: the main window's preload
 *  and sandbox, and on a Mac with the native look an inset title bar over the page's own header. They never draw the update
 *  notice and cannot use the main window's requests (Talk, the look): those check for the main window. */
const appWindows = new WeakSet<WebContents>();
const appWindowOptions = (): BrowserWindowConstructorOptions => ({
  minWidth: 480,
  minHeight: 360,
  autoHideMenuBar: true,
  backgroundColor: nativeTheme.shouldUseDarkColors ? "#1e1e1e" : "#ffffff",
  ...(winNative && process.platform === "darwin" ? { titleBarStyle: "hiddenInset" as const, trafficLightPosition: { x: 18, y: 18 } } : {}),
  webPreferences: { preload: join(__dirname, "preload.cjs"), contextIsolation: true, sandbox: true, nodeIntegration: false, spellcheck: true },
});
ipcMain.on("brevduva:native-info", (e) => {
  const main = !!win && e.sender === win.webContents;
  const chrome = winNative && (main || (process.platform === "darwin" && appWindows.has(e.sender)));
  e.returnValue = { chrome, accent: accentColor(), platform: process.platform, appName: APP_NAME, appIcon: BREVDUVA_ICON };
});
ipcMain.on("brevduva:set-native-look", (e, on: unknown) => {
  if (!win || e.sender !== win.webContents || !nativePlatform) return;
  config.nativeLook = !!on;
  saveConfig();
  if (process.platform === "darwin") win.setVibrancy(wantLook() ? "sidebar" : null);
  if (wantNative() !== winNative) rebuildWindow().catch((err) => log(`could not rebuild the window: ${err}`));
});
// the accent colour changed in System Settings: the page follows at once
if (process.platform === "darwin") systemPreferences.subscribeNotification("AppleColorPreferencesChangedNotification", () => win?.webContents.send("brevduva:accent", accentColor()));
else if (process.platform === "linux") watchLinuxAccent(() => win?.webContents.send("brevduva:accent", accentColor()));
else systemPreferences.on?.("accent-color-changed" as any, () => win?.webContents.send("brevduva:accent", accentColor()));
nativeTheme.on("updated", () => { if (winNative && process.platform === "linux") win?.setTitleBarOverlay(gnomeOverlay()); });

/** Opens a new window made the way the look now wants, at the same place, and closes the old one once the new one shows. */
async function rebuildWindow() {
  const old = win;
  const wasVisible = !!old?.isVisible();
  createWindow();
  await win!.loadURL(origin ? `${origin}/` : splash("Starting Mail…"));
  if (wasVisible) win!.show();
  old?.destroy();
}

function createWindow() {
  const b = config.bounds ?? { width: 1280, height: 820 };
  winNative = wantNative();
  const created = win = new BrowserWindow({
    ...b,
    minWidth: 720,
    minHeight: 480,
    title: APP_NAME,
    show: false,
    backgroundColor: "#00000000",
    ...(winNative && process.platform === "darwin" ? { titleBarStyle: "hiddenInset" as const, trafficLightPosition: { x: 20, y: 19 }, visualEffectState: "followWindow" as const, ...(wantLook() ? { vibrancy: "sidebar" as const } : {}) } : {}),
    ...(winNative && process.platform === "linux" ? { titleBarStyle: "hidden" as const, titleBarOverlay: gnomeOverlay(), autoHideMenuBar: true } : {}),
    webPreferences: {
      preload: join(__dirname, "preload.cjs"),
      contextIsolation: true,
      sandbox: true,
      nodeIntegration: false,
      spellcheck: true,
    },
  });
  if (b.maximized) win.maximize();
  win.once("ready-to-show", () => win?.show());
  const remember = () => { if (!win || win.isMinimized() || win.isFullScreen()) return; config.bounds = { ...(win.isMaximized() ? config.bounds ?? win.getBounds() : win.getBounds()), maximized: win.isMaximized() }; };
  win.on("resize", remember);
  win.on("move", remember);
  win.on("focus", () => { if (service) refreshCerts(); }); // a certificate saved meanwhile counts at once
  win.on("close", (e) => {
    saveConfig();
    // On macOS the app keeps running with the window closed (new mail still shows a notification and the badge); ⌘Q quits.
    if (process.platform === "darwin" && !quitting) { e.preventDefault(); win?.hide(); }
  });
  win.on("closed", () => { if (win === created) win = null; }); // (an old window closed after a rebuild is not the current one)
  win.webContents.on("did-start-navigation", (_e, _url, _inPlace, isMainFrame) => { if (isMainFrame) rendererReady = false; });
}

function showWindow() {
  if (!win) return;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
}

/** Ask the page to open something: { compose, subject, body } or { message }. Held until the page says it is ready. */
function navigate(open: unknown) {
  if (win && rendererReady) win.webContents.send("brevduva:navigate", open);
  else pendingNav.push(open);
  showWindow();
}
ipcMain.on("brevduva:ready", (e) => {
  if (!win || e.sender !== win.webContents || !e.senderFrame?.url.startsWith(`${origin}/`)) return;
  rendererReady = true;
  for (const n of pendingNav.splice(0)) win.webContents.send("brevduva:navigate", n);
});

// ---- Nextcloud Talk conversations: in Hubbub, Nextcloud Talk or the browser (talk.ts) ----
const fromPage = (e: Electron.IpcMainInvokeEvent) => !!win && e.sender === win.webContents && !!e.senderFrame?.url.startsWith(`${origin}/`);
ipcMain.handle("brevduva:open-talk", async (e, link: unknown) => {
  if (!fromPage(e)) return { app: null };
  const url = talkUrl(link);
  if (!url) return { app: null };
  return openTalk(win, url, config.talkApp, (a) => { config.talkApp = a; saveConfig(); });
});
ipcMain.handle("brevduva:talk-apps", async (e) => (fromPage(e) ? { ...(await detectTalkApps()), choice: config.talkApp ?? null } : null));
ipcMain.handle("brevduva:set-talk-app", (e, a: unknown) => {
  if (!fromPage(e)) return;
  config.talkApp = a === "hubbub" || a === "talk" || a === "web" ? a : undefined;
  saveConfig();
});

/** mailto:a@example.com,b@example.com?subject=…&body=… → a new message. */
function openMailto(link: string) {
  try {
    const u = new URL(link);
    const q = u.searchParams;
    const to = [decodeURIComponent(u.pathname), ...q.getAll("to")].join(",").split(",").map((s) => s.trim()).filter(Boolean).join(", ");
    navigate({ compose: to.slice(0, 2000), subject: (q.get("subject") ?? "").slice(0, 998), body: (q.get("body") ?? "").slice(0, 100_000) });
  } catch (e) { log(`could not open ${link.slice(0, 200)}: ${e}`); }
}

// ---- links and windows: the app's own pages stay in the app, web links open in the browser, everything else is refused ----
const isApp = (url: string) => origin !== "" && (url === origin || url.startsWith(`${origin}/`));
function openOutside(url: string) {
  if (/^mailto:/i.test(url)) openMailto(url);
  else if (/^https?:/i.test(url)) shell.openExternal(url).catch(() => {});
}
app.on("web-contents-created", (_e, contents: WebContents) => {
  contents.setWindowOpenHandler(({ url }) => {
    if (isApp(url)) return { action: "allow", overrideBrowserWindowOptions: appWindowOptions() };
    openOutside(url);
    return { action: "deny" };
  });
  contents.on("did-create-window", (w) => { appWindows.add(w.webContents); });
  contents.on("will-navigate", (e, url) => { if (!isApp(url) && !url.startsWith("data:")) { e.preventDefault(); openOutside(url); } });
  contents.on("will-attach-webview", (e) => e.preventDefault());
  contents.on("context-menu", (_e, p) => {
    const items: MenuItemConstructorOptions[] = [];
    if (p.misspelledWord) {
      for (const s of p.dictionarySuggestions.slice(0, 5)) items.push({ label: s, click: () => contents.replaceMisspelling(s) });
      items.push({ label: "Add to Dictionary", click: () => contents.session.addWordToSpellCheckerDictionary(p.misspelledWord) }, { type: "separator" });
    }
    if (p.linkURL && /^(https?|mailto):/i.test(p.linkURL)) items.push({ label: "Copy Link", click: () => clipboard.writeText(p.linkURL) }, { type: "separator" });
    if (p.isEditable) items.push({ role: "cut" }, { role: "copy" }, { role: "paste" }, { type: "separator" }, { role: "selectAll" });
    else if (p.selectionText) items.push({ role: "copy" });
    while (items.at(-1)?.type === "separator") items.pop();
    if (items.length) Menu.buildFromTemplate(items).popup();
  });
});
app.on("ready", () => {
  // The page needs no camera, microphone, location or the like.
  session.defaultSession.setPermissionRequestHandler((_wc, perm, cb) => cb(perm === "clipboard-sanitized-write" || perm === "fullscreen"));
  // Saving an attachment (or a whole message) to the computer: ask where, starting in Downloads with the file's own name.
  session.defaultSession.on("will-download", (_e, item) => {
    // development builds can save without asking, for automated checks (NCMAIL_DESKTOP_TEST_DOWNLOADS=<folder>)
    const testDir = !app.isPackaged ? process.env.NCMAIL_DESKTOP_TEST_DOWNLOADS : undefined;
    if (testDir) item.setSavePath(join(testDir, item.getFilename()));
    else item.setSaveDialogOptions({ title: "Save", defaultPath: join(app.getPath("downloads"), item.getFilename()) });
    log(`download: ${item.getFilename()} (${item.getTotalBytes()} bytes)`);
    item.once("done", (_ev, state) => {
      log(`download ${state}: ${item.getFilename()}`);
      if (state === "completed" && process.platform === "darwin") app.dock?.downloadFinished(item.getSavePath());
    });
  });
});

// ---- new mail: the dock badge and notifications, refreshed when the service says something changed ----
const shown = new Map<string, Notification>();
async function service_<T>(path: string, init: RequestInit = {}): Promise<T> {
  const r = await fetch(`${origin}${path}`, { ...init, headers: { ...(init.headers as any), "x-brevduva-desktop": TOKEN } });
  if (!r.ok) throw new Error(`${path}: ${r.status}`);
  return r.json() as Promise<T>;
}
let refreshTimer: NodeJS.Timeout | null = null;
const refreshSoon = () => { if (refreshTimer) return; refreshTimer = setTimeout(() => { refreshTimer = null; refresh().catch((e) => log(`refresh failed: ${e}`)); }, 800); };
async function refresh() {
  if (!service || quitting) return;
  const { unread } = await service_<{ unread: number }>("/api/desktop/unread");
  app.setBadgeCount(unread);
  if (unread !== totalUnread) { totalUnread = unread; refreshTray(); }
  const n = await service_<{ new: { id: string; subject: string; from: string; account: string; quiet?: boolean }[]; done: string[] }>("/api/desktop/notifications", { method: "POST" });
  for (const id of n.done) { shown.get(id)?.close(); shown.delete(id); }
  if (n.new.length || n.done.length) log(`new mail: ${n.new.length} to announce, ${n.done.length} read since; ${unread} unread in the inboxes`);
  if (!Notification.isSupported()) return;
  // (in quiet hours: none shown, as on Linux; the badge still counts them)
  const loud = n.new.filter((m) => !m.quiet);
  const fresh = loud.slice(0, 5);
  for (const m of fresh) {
    const note = new Notification({ title: m.from || "New mail", subtitle: m.account, body: m.subject || "(no subject)" });
    note.on("click", () => { navigate({ message: m.id }); shown.delete(m.id); });
    note.show();
    shown.set(m.id, note);
  }
  if (loud.length > fresh.length) new Notification({ title: "New mail", body: `${loud.length - fresh.length} more new messages` }).show();
}
/** Follows the service's live event stream (the same one the page uses); reconnects when it drops. */
function watchMail() {
  setInterval(refreshSoon, 60_000).unref();
  refreshSoon();
  const follow = async () => {
    while (!quitting) {
      try {
        const r = await fetch(`${origin}/api/events`, { headers: { "x-brevduva-desktop": TOKEN, accept: "text/event-stream" } });
        if (!r.ok || !r.body) throw new Error(`events: ${r.status}`);
        const dec = new TextDecoder();
        for await (const chunk of r.body as any as AsyncIterable<Uint8Array>) if (dec.decode(chunk, { stream: true }).includes("data:")) refreshSoon();
      } catch { /* the service restarted or is stopping */ }
      await new Promise((r) => setTimeout(r, 3000));
    }
  };
  follow();
}

// ---- the update notice inside the window (notice.ts says which, noticeview.ts draws it from the preload script) ----
let updated: { version: string; highlights: string[] } | null = null;
const dismissed = new Set<string>(); // put off with Later or Close: hidden until the notice changes
/** The notice to show now; with `all`, also one that was put off. */
function currentNotice(all = false): Notice | null {
  return noticeFor(updater?.state() ?? { kind: "idle" }, { current: app.getVersion(), updated, dismissed: all ? new Set() : dismissed });
}
const onPage = (wc: WebContents | undefined) => !!origin && !!win && wc === win.webContents && wc.getURL().startsWith(`${origin}/`);
function pushNotice() { if (win && onPage(win.webContents)) win.webContents.send("brevduva:notice", currentNotice()); }
// (the preload script runs only in the main frame; the frame's address is checked as for the other requests from the page)
const fromApp = (e: Electron.IpcMainEvent | Electron.IpcMainInvokeEvent) => onPage(e.sender) && !!e.senderFrame?.url.startsWith(`${origin}/`);
ipcMain.handle("brevduva:notice", (e) => (fromApp(e) ? currentNotice() : null));
ipcMain.on("brevduva:notice-action", (e, a: { action?: unknown; kind?: unknown; version?: unknown } | null) => {
  if (!fromApp(e)) return;
  const n = currentNotice();
  // only for the notice that is showing (a click on one that has just changed does nothing)
  if (!n || a?.kind !== n.kind || a?.version !== n.version) return;
  const s = updater?.state();
  switch (a.action) {
    case "download": if (s?.kind === "available") void shell.openExternal(manualDownload(s.release, process.platform, process.arch)); break;
    case "notes": if (s?.kind === "available") void shell.openExternal(s.release.html_url); break;
    case "changes": void shell.openExternal(changesUrl(n.version)); break;
    case "restart": if (s?.kind === "ready") updater?.restartNow(); break;
    case "later": case "close": dismissed.add(noticeKey(n)); if (n.kind === "updated") updated = null; break;
    default: return;
  }
  pushNotice();
});

// ---- the menu bar icon (a Mac) or the tray icon (Windows, Linux): unread mail and the next meeting (menubar.ts says
// what; the page sends what it knows with window.brevduvaDesktop.setMenuBar, NCMail 0.11.2 and later) ----
let tray: Tray | null = null;
let trayState: MenuBarState | null = null;
let totalUnread: number | undefined;
let trayTimer: NodeJS.Timeout | null = null;
let lastTrayLog = "";
const TRAY = join(__dirname, "tray");
const clock = (t: number) => new Date(t).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
/** The tray's picture: on a Mac the template image (the count is written next to it), elsewhere the icon with the count on it. */
function trayImage(unread: number) {
  if (process.platform === "darwin") { const i = nativeImage.createFromPath(join(TRAY, "trayTemplate.png")); i.setTemplateImage(true); return i; }
  const name = countName(unread);
  const file = name ? `tray-${name}` : "tray";
  // Linux trays take the picture at its size: the sharper one, which they scale to the panel
  return nativeImage.createFromPath(join(TRAY, process.platform === "linux" ? `${file}@2x.png` : `${file}.png`));
}
ipcMain.on("brevduva:menubar", (e, state: unknown) => {
  if (!fromApp(e)) return; // the main window's page only (not a message written in a window of its own)
  const next = state === null ? null : parseMenuBarState(state);
  if (JSON.stringify(next) === JSON.stringify(trayState)) return;
  trayState = next;
  refreshTray();
});
function trayAction(a: MenuBarAction) {
  showWindow();
  win?.webContents.send("brevduva:menubar-action", a);
}
/** Draws the icon and its menu as things are now, and again when they change by themselves (a countdown, a meeting starting). */
function refreshTray() {
  if (trayTimer) { clearTimeout(trayTimer); trayTimer = null; }
  const mac = process.platform === "darwin";
  if (config.menuBar === false || !origin || quitting) {
    tray?.destroy();
    tray = null;
    if (process.platform === "win32") win?.setOverlayIcon(null, "");
    return;
  }
  const v = menuBarView(trayState, Date.now(), clock, totalUnread);
  // (counts only: the log keeps no meeting names or mail)
  const said = `${v.unread} unread, ${trayState ? `${trayState.events.length} meetings, ${trayState.mail.length} accounts from the page` : "nothing from the page yet"}`;
  if (said !== lastTrayLog) { lastTrayLog = said; log(`menu bar: ${said}`); }
  if (!tray) {
    tray = new Tray(trayImage(v.unread));
    if (!mac) { tray.on("click", showWindow); tray.on("double-click", showWindow); }
  }
  if (mac) tray.setTitle(v.title ? ` ${v.title}` : "", { fontType: "monospacedDigit" });
  else tray.setImage(trayImage(v.unread));
  tray.setToolTip(v.tooltip);
  if (process.platform === "win32") {
    const name = countName(v.unread);
    win?.setOverlayIcon(name ? nativeImage.createFromPath(join(TRAY, `overlay-${name}.png`)) : null, name ? `${v.unread} unread` : "");
  }
  // the page's lines once it has sent them (an older page sends none: then the icon has the count and the app's own items)
  const lines: MenuItemConstructorOptions[] = trayState ? v.lines.map((l) => "separator" in l ? { type: "separator" as const }
    : l.action ? { label: l.label, click: () => trayAction(l.action!) }
    : { label: l.label, enabled: false }) : [];
  const own: MenuItemConstructorOptions[] = [
    { label: `Open ${APP_NAME}`, click: showWindow },
    updateItems()[0]!,
    { type: "separator" },
    { label: `Quit ${APP_NAME}`, click: () => app.quit() },
  ];
  tray.setContextMenu(Menu.buildFromTemplate([...lines, ...(lines.length ? [{ type: "separator" as const }] : []), ...own]));
  if (v.refreshAt !== null) trayTimer = setTimeout(refreshTray, Math.min(Math.max(v.refreshAt - Date.now(), 0) + 250, 6 * 3_600_000));
}
const menuBarItem = (): MenuItemConstructorOptions => ({
  label: process.platform === "darwin" ? "Show in Menu Bar" : "Show in System Tray", type: "checkbox", checked: config.menuBar !== false,
  click: (i) => { config.menuBar = i.checked; saveConfig(); refreshTray(); },
});

// ---- menu ----
let updater: Updater | null = null;
function updateItems(): MenuItemConstructorOptions[] {
  const s = updater?.state() ?? { kind: "idle" as const };
  return [
    s.kind === "busy" ? { label: s.what, enabled: false }
      : s.kind === "ready" ? { label: `Restart to Install Brevduva ${s.version}`, click: () => updater?.restartNow() }
      : s.kind === "available" ? { label: `Download Brevduva ${s.version}…`, click: () => shell.openExternal(s.release.html_url) }
      : { label: "Check for Updates…", click: () => void updater?.check(true) },
    { label: "Check for Updates Automatically", type: "checkbox", checked: config.autoUpdate !== false, click: (i) => { config.autoUpdate = i.checked; saveConfig(); } },
  ];
}
function buildMenu() {
  const mac = process.platform === "darwin", windows = process.platform === "win32";
  // Settings where each system has them: the app menu on a Mac (Cmd+,), File on Windows, Edit > Preferences on Linux (Ctrl+,)
  const settings: MenuItemConstructorOptions = { id: "settings", label: mac ? "Settings…" : windows ? "Settings" : "Preferences", accelerator: "CmdOrCtrl+,", click: () => navigate({ settings: true }) };
  const template: MenuItemConstructorOptions[] = [
    ...(mac ? [{ label: APP_NAME, submenu: [
      { role: "about" }, { type: "separator" },
      settings, { type: "separator" },
      ...updateItems(), { type: "separator" },
      menuBarItem(),
      { label: "Make Brevduva the Default Mail App", click: makeDefault },
      { type: "separator" }, { role: "services" }, { type: "separator" },
      { role: "hide" }, { role: "hideOthers" }, { role: "unhide" }, { type: "separator" }, { role: "quit" },
    ] } as MenuItemConstructorOptions] : []),
    { label: "File", submenu: [
      { label: "New Message", accelerator: "CmdOrCtrl+N", click: () => navigate({ compose: "" }) },
      { type: "separator" },
      ...(!mac ? [{ label: "Make Brevduva the Default Mail App", click: makeDefault }, { type: "separator" }] as MenuItemConstructorOptions[] : []),
      ...(windows ? [settings, { type: "separator" }] as MenuItemConstructorOptions[] : []),
      mac ? { role: "close" } : { role: "quit" },
    ] },
    mac || windows ? { role: "editMenu" } : { label: "Edit", submenu: [
      { role: "undo" }, { role: "redo" }, { type: "separator" },
      { role: "cut" }, { role: "copy" }, { role: "paste" }, { role: "delete" }, { type: "separator" }, { role: "selectAll" },
      { type: "separator" }, settings,
    ] },
    { label: "View", submenu: [
      { id: "view-mail", label: "Mail", accelerator: "CmdOrCtrl+1", click: () => navigate({ view: "mail" }) },
      { id: "view-calendar", label: "Calendar", accelerator: "CmdOrCtrl+2", click: () => navigate({ view: "calendar" }) },
      { id: "view-contacts", label: "Contacts", accelerator: "CmdOrCtrl+3", click: () => navigate({ view: "contacts" }) },
      { type: "separator" },
      ...(!mac ? [menuBarItem(), { type: "separator" }] as MenuItemConstructorOptions[] : []),
      { role: "reload" }, { role: "forceReload" }, { role: "toggleDevTools" }, { type: "separator" },
      { role: "resetZoom" }, { role: "zoomIn" }, { role: "zoomOut" }, { type: "separator" }, { role: "togglefullscreen" },
    ] },
    { role: "windowMenu" },
    { role: "help", submenu: [
      { label: "Open Logs Folder", click: () => shell.openPath(LOGS) },
      { label: "Show Data Folder", click: () => shell.openPath(DATA) },
      { type: "separator" },
      { label: "Brevduva on GitHub", click: () => shell.openExternal("https://github.com/martindahlswe/brevduva") },
      ...(!mac ? [{ type: "separator" }, ...updateItems()] as MenuItemConstructorOptions[] : []),
    ] },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}
function makeDefault() {
  const ok = app.setAsDefaultProtocolClient("mailto");
  dialog.showMessageBox({ type: ok ? "info" : "warning", message: ok ? "Brevduva now opens mail links." : "Brevduva could not be made the default mail app.", detail: ok ? "Clicking an email address in a browser or another app starts a new message here." : "Choose it in your system's default apps settings instead." });
}

app.on("activate", () => { if (win) showWindow(); });
app.on("window-all-closed", () => { if (process.platform !== "darwin") app.quit(); });

// ---- quitting: stop the service, then the database (so it shuts down cleanly) ----
let stopped = false;
app.on("before-quit", (e) => {
  quitting = true;
  if (stopped) return;
  e.preventDefault();
  saveConfig();
  (async () => {
    const s = service;
    if (s) {
      const gone = new Promise<void>((r) => s.once("exit", () => r()));
      s.kill();
      await Promise.race([gone, new Promise((r) => setTimeout(r, 5000))]);
    }
    await pgServer?.stop().catch((err) => log(`stopping PostgreSQL: ${err}`));
    updater?.installOnQuit(); // a downloaded update replaces the app once nothing runs from it any more
  })().finally(() => { stopped = true; app.quit(); });
});

function fatal(e: unknown) {
  const msg = e instanceof Error ? e.message : String(e);
  log(`could not start: ${msg}`);
  dialog.showErrorBox("Brevduva could not start", `${msg}\n\nLogs: ${LOGS}`);
  quitting = true;
  app.quit();
}

function splash(text: string) {
  const html = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'"><title>${APP_NAME}</title><style>
    :root{color-scheme:light dark}body{margin:0;height:100vh;display:grid;place-items:center;font:15px -apple-system,system-ui,sans-serif;color:#666;background:#fff}
    @media(prefers-color-scheme:dark){body{background:#171717;color:#aaa}}
    .s{width:22px;height:22px;border:2px solid currentColor;border-right-color:transparent;border-radius:50%;animation:r .8s linear infinite;margin:0 auto 14px}
    @keyframes r{to{transform:rotate(360deg)}}</style><div><div class="s"></div>${text}</div>`;
  return `data:text/html;charset=utf-8,${encodeURIComponent(html)}`;
}
