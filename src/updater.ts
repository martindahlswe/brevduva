// The app's side of updating (src/update.ts does the work): when to check, what to tell the user, and installing the
// downloaded version when the app quits or the user chooses to restart.
import { app, dialog, Notification, shell } from "electron";
import { checkLatest, detectInstall, download, install, type Install, type Release } from "./update.ts";

const FIRST_CHECK = 60_000;          // a minute after start, when the mail has had its turn
const EVERY = 6 * 60 * 60_000;

export type UpdateState =
  | { kind: "idle" }
  | { kind: "busy"; what: string }
  | { kind: "available"; version: string; release: Release }    // cannot install itself: the user downloads it
  | { kind: "ready"; version: string; file: string };           // downloaded and checked: installed when the app quits

export interface Updater {
  state(): UpdateState;
  check(manual: boolean): Promise<void>;
  /** Called while quitting, after the service and the database have stopped. True when the app is relaunched. */
  installOnQuit(): void;
  restartNow(): void;
}

export function createUpdater(o: { log: (s: string) => void; auto: () => boolean; changed: () => void }): Updater {
  // Development builds update nothing, but can be pointed at a test server to try the checking (test/app.test.ts)
  const api = app.isPackaged ? undefined : process.env.BREVDUVA_UPDATE_API;
  const inst: Install = detectInstall({ platform: process.platform, execPath: process.execPath, packaged: app.isPackaged, appImage: process.env.APPIMAGE });
  let state: UpdateState = { kind: "idle" };
  let relaunch = false;
  let installed = false;
  const set = (s: UpdateState) => { state = s; o.changed(); };

  async function check(manual: boolean) {
    if (state.kind === "busy") return;
    if (state.kind === "ready") { if (manual) await offerRestart(state.version); return; }
    if (!app.isPackaged && !api) {
      if (manual) await dialog.showMessageBox({ type: "info", message: "Development builds do not update.", detail: "Build from the latest source instead, or set BREVDUVA_UPDATE_API to try the checking." });
      return;
    }
    set({ kind: "busy", what: "Checking for Updates…" });
    try {
      const r = await checkLatest({ current: app.getVersion(), install: inst, arch: process.arch, api });
      o.log(`update check: latest is ${r.version}, this is ${app.getVersion()}${r.newer ? ` (newer; ${r.asset ? r.asset.name : `no package for this install: ${inst.kind === "manual" ? inst.why : "none in the release"}`})` : ""}`);
      if (!r.newer) {
        set({ kind: "idle" });
        if (manual) await dialog.showMessageBox({ type: "info", message: "Brevduva is up to date.", detail: `You have version ${app.getVersion()}, the latest.` });
        return;
      }
      if (!r.asset) {
        set({ kind: "available", version: r.version, release: r.release });
        const why = inst.kind === "manual" ? ` This copy cannot update itself: ${inst.why}.` : "";
        if (manual) await offerDownload(r.version, r.release, why);
        else notify(`Brevduva ${r.version} is available`, "Click to download it.", () => shell.openExternal(r.release.html_url));
        return;
      }
      set({ kind: "busy", what: `Downloading Brevduva ${r.version}…` });
      const file = await download(r.asset);
      o.log(`update: downloaded and checked ${file}`);
      set({ kind: "ready", version: r.version, file });
      if (manual) await offerRestart(r.version);
      else notify(`Brevduva ${r.version} is ready`, "It is installed when you quit. Click to restart now.", () => restartNow());
    } catch (e) {
      o.log(`update check failed: ${e instanceof Error ? e.message : e}`);
      set({ kind: "idle" });
      if (manual) await dialog.showMessageBox({ type: "warning", message: "Could not check for updates.", detail: e instanceof Error ? e.message : String(e) });
    }
  }

  async function offerRestart(version: string) {
    const { response } = await dialog.showMessageBox({ type: "info", buttons: ["Restart Now", "Later"], defaultId: 0, cancelId: 1, message: `Brevduva ${version} is ready to install.`, detail: "Restart now, or it is installed the next time you quit." });
    if (response === 0) restartNow();
  }
  async function offerDownload(version: string, release: Release, why: string) {
    const { response } = await dialog.showMessageBox({ type: "info", buttons: ["Download", "Later"], defaultId: 0, cancelId: 1, message: `Brevduva ${version} is available.`, detail: `You have version ${app.getVersion()}.${why}` });
    if (response === 0) await shell.openExternal(release.html_url);
  }
  function notify(title: string, body: string, click: () => void) {
    if (!Notification.isSupported()) return;
    const n = new Notification({ title, body });
    n.on("click", click);
    n.show();
  }

  function restartNow() { relaunch = true; app.quit(); }

  function installOnQuit() {
    if (state.kind !== "ready" || installed) return;
    installed = true;
    try {
      install(inst, state.file, state.version, relaunch);
      o.log(`update: installing ${state.version}${relaunch ? " and restarting" : ""}`);
      // macOS and Windows start the new version themselves once it is in place; an AppImage is already replaced
      if (relaunch && inst.kind === "appimage") app.relaunch({ execPath: inst.file, args: process.argv.slice(1) });
    } catch (e) {
      o.log(`update: install failed: ${e instanceof Error ? e.message : e}`);
      if (relaunch) app.relaunch();
    }
  }

  const first = (!app.isPackaged && Number(process.env.BREVDUVA_UPDATE_DELAY)) || FIRST_CHECK;
  setTimeout(() => { if (o.auto()) void check(false); }, first).unref();
  setInterval(() => { if (o.auto()) void check(false); }, EVERY).unref();

  return { state: () => state, check, installOnQuit, restartNow };
}
