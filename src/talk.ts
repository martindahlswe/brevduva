import { app, clipboard, dialog, shell, type BrowserWindow } from "electron";
import { execFile, spawn } from "node:child_process";
import { appendFileSync, existsSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

/**
 * Nextcloud Talk conversations (a meeting's link, or a chat a mail was shared to) open in a desktop app when one is installed:
 *  - Hubbub (github.com/tobberydberg/hubbub): its links are the Nextcloud link with "hubbub" in place of "https", and open the
 *    conversation itself (hubbub://cloud.example.com/call/{token}, #message_{id} for a message);
 *  - Nextcloud Talk (github.com/nextcloud/talk-desktop): it has no links or command line to open a conversation, so it is
 *    started and the conversation's link is put on the clipboard (Talk opens a conversation link pasted into a chat).
 * With both installed the person chooses, and can make the choice stick; with neither, Talk opens in the browser.
 */
export type TalkApp = "hubbub" | "talk" | "web";
export interface TalkApps { hubbub: boolean; talk: string | null }

const TALK_MAC_ID = "com.nextcloud.talk.mac";
const TALK_FLATPAK_ID = "com.nextcloud.talk";
const run = (cmd: string, args: string[]) => new Promise<string>((ok) => execFile(cmd, args, { timeout: 3000 }, (err, out) => ok(err ? "" : String(out).trim())));

/** Which of the two apps are installed (looked up each time: one may have been installed or removed meanwhile). */
export async function detectTalkApps(): Promise<TalkApps> {
  const hubbub = !!app.getApplicationNameForProtocol("hubbub://example.com/call/x");
  let talk: string | null = null;
  if (process.platform === "darwin") {
    talk = ["/Applications/Nextcloud Talk.app", join(homedir(), "Applications", "Nextcloud Talk.app")].find(existsSync) ?? null;
    if (!talk) talk = (await run("mdfind", [`kMDItemCFBundleIdentifier == '${TALK_MAC_ID}'`])).split("\n").find(Boolean) ?? null;
  } else if (process.platform === "win32") {
    const local = process.env.LOCALAPPDATA ?? "", programs = process.env.ProgramFiles ?? "C:\\Program Files";
    talk = [join(local, "NextcloudTalk", "Nextcloud Talk.exe"), join(local, "Programs", "Nextcloud Talk", "Nextcloud Talk.exe"), join(programs, "Nextcloud Talk", "Nextcloud Talk.exe")].find(existsSync) ?? null;
  } else {
    talk = (await run("flatpak", ["info", TALK_FLATPAK_ID])) ? `flatpak:${TALK_FLATPAK_ID}` : null;
  }
  return { hubbub, talk };
}

/** A Nextcloud Talk conversation link this app made or found: https, a server, /call/{token}, perhaps #message_{id}. */
export function talkUrl(value: unknown): URL | null {
  if (typeof value !== "string" || value.length > 2048) return null;
  try {
    const u = new URL(value);
    if (u.protocol !== "https:" && u.protocol !== "http:") return null;
    if (!/\/call\/[a-z0-9]{4,64}\/?$/i.test(u.pathname) || (u.hash && !/^#message_\d+$/.test(u.hash)) || u.username || u.password) return null;
    return u;
  } catch { return null; }
}

function startTalk(where: string) {
  if (process.platform === "darwin") return void execFile("open", ["-b", TALK_MAC_ID], () => {});
  if (where.startsWith("flatpak:")) return void spawn("flatpak", ["run", where.slice(8)], { detached: true, stdio: "ignore" }).unref();
  spawn(where, [], { detached: true, stdio: "ignore" }).unref();
}

export interface TalkResult { app: TalkApp | null; copied?: boolean }

/** Opens the conversation where the person wants it; asks (once, or every time) when both apps are there. */
// development builds only: record what would open (and answer the question) instead of opening apps, for automated checks
const testLog = !app.isPackaged ? process.env.NCMAIL_DESKTOP_TEST_TALK : undefined;
const testAnswer = !app.isPackaged ? process.env.NCMAIL_DESKTOP_TEST_TALK_ANSWER : undefined; // "0".."3", ",always" to tick the box

export async function openTalk(win: BrowserWindow | null, url: URL, saved: TalkApp | undefined, save: (a: TalkApp | undefined) => void): Promise<TalkResult> {
  const apps = await detectTalkApps();
  const did = (what: Record<string, unknown>) => { if (testLog) appendFileSync(testLog, JSON.stringify({ ...what, url: url.toString() }) + "\n"); return !!testLog; };
  const have = (a: TalkApp) => a === "web" || (a === "hubbub" ? apps.hubbub : !!apps.talk);
  let choice: TalkApp | null = saved && have(saved) ? saved : null;
  if (!choice) {
    if (apps.hubbub && apps.talk) {
      const box = { type: "question" as const, message: "Open this conversation in…", detail: "Both Hubbub and Nextcloud Talk are installed. Nextcloud Talk cannot be opened at a conversation by other apps: it starts, and the conversation's link is copied.",
        buttons: ["Hubbub", "Nextcloud Talk", "Web browser", "Cancel"], defaultId: 0, cancelId: 3, checkboxLabel: "Always use this app (change it in Settings > General)", checkboxChecked: false };
      const r = testAnswer !== undefined
        ? (did({ asked: box.buttons }), { response: Number(testAnswer.split(",")[0]), checkboxChecked: testAnswer.includes("always") })
        : win ? await dialog.showMessageBox(win, box) : await dialog.showMessageBox(box);
      if (r.response === 3) return { app: null };
      choice = (["hubbub", "talk", "web"] as const)[r.response]!;
      if (r.checkboxChecked) save(choice);
    } else choice = apps.hubbub ? "hubbub" : apps.talk ? "talk" : "web";
  }
  if (choice === "hubbub") { if (!did({ open: url.toString().replace(/^https?:/i, "hubbub:") })) await shell.openExternal(url.toString().replace(/^https?:/i, "hubbub:")); return { app: "hubbub" }; }
  if (choice === "talk") { clipboard.writeText(url.toString()); if (!did({ start: apps.talk })) startTalk(apps.talk!); return { app: "talk", copied: true }; }
  if (!did({ open: url.toString() })) await shell.openExternal(url.toString());
  return { app: "web" };
}
