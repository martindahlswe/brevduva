import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { ncParam, type NcConn } from "./nc.ts";
import { Icon } from "./icons.tsx";
import { IconButton, Skeleton, useDialog, useToast } from "./ui.tsx";
import type { TalkOptions } from "./integrations.ts";
import { t } from "./i18n.ts";

/**
 * A Talk meeting on an event: who can join, a password, the lobby. Talk keeps these on the conversation and never gives a password
 * back once it is set, so the password goes into the event's description (`Talk password: …`), where the attendees find it in the
 * invitation. The link goes into the location when there is no place, otherwise under the description (`Talk meeting: …`).
 * Those lines are written on Save and never shown as notes: the editor and the event panel show them as the meeting.
 */
export interface MeetingInfo { token: string; name: string; url: string; public: boolean; hasPassword: boolean; lobby: boolean; lobbyTimer: number; canModerate: boolean; canDelete: boolean; eventRoom: boolean }
/** What the editor will set: `password` is a new one (a string), none (null), or, on a meeting that exists, unchanged (undefined). */
export interface MeetingOpts { public: boolean; password: string | null | undefined; lobby: boolean }

/** The conversation's token from its link (…/call/<token>). */
export const talkToken = (link: string) => /\/call\/([a-z0-9]{4,64})/i.exec(link)?.[1] ?? null;

const PW_LINE = /^Talk password: (\S+)[ \t]*$/m;
/** The meeting's password as written in an event's description, or null. */
export const passwordIn = (notes: string) => PW_LINE.exec(notes)?.[1] ?? null;
const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The person's own notes: the description without the meeting's link and password lines (old events wrote them the same way). */
export function notesOnly(description: string, url: string | null): string {
  if (!url) return description;
  return description
    .replace(new RegExp(`^(?:Talk meeting: )?${esc(url)}[ \\t]*$`, "gm"), "")
    .replace(/^Talk password: \S+[ \t]*$/gm, "")
    .replace(/\n{3,}/g, "\n\n").trim();
}
/** The place, without the meeting's link. */
export const placeOnly = (location: string, url: string | null) =>
  url ? location.replace(url, "").replace(/^[\s,;·-]+|[\s,;·-]+$/g, "") : location;
/** What is saved: the link in the location when there is no place, otherwise under the notes; the password under the notes. */
export function withMeeting(location: string, notes: string, url: string, password: string | null): [string, string] {
  const lines: string[] = [];
  let place = location.trim();
  if (!place) place = url; else lines.push(`Talk meeting: ${url}`);
  if (password) lines.push(`Talk password: ${password}`);
  return [place, [notes.trim(), lines.join("\n")].filter(Boolean).join("\n\n")];
}
/** "cloud.example.org/call/abc123": the link without the noise. */
export function shortLink(url: string): string {
  try { const u = new URL(url); return `${u.host}${u.pathname.replace("/index.php/", "/")}`; } catch { return url; }
}

/** A password that is easy to read out and type: three groups of five, with upper and lower case letters and digits. */
export function newPassword(): string {
  const set = "ABCDEFGHJKMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789"; // nothing that looks like something else (0/O, 1/l/I)
  for (;;) {
    const n = crypto.getRandomValues(new Uint32Array(15));
    const s = Array.from(n, (x) => set[x % set.length]).join("");
    if (/[A-Z]/.test(s) && /[a-z]/.test(s) && /\d/.test(s)) return `${s.slice(0, 5)}-${s.slice(5, 10)}-${s.slice(10)}`;
  }
}

/** A meeting's settings as Talk has them; undefined while loading, null when Talk cannot say (not in it, gone, Talk off). */
export function useMeetingInfo(token: string | null, enabled: boolean, conn?: NcConn | null): MeetingInfo | null | undefined {
  const [info, setInfo] = useState<MeetingInfo | null | undefined>(undefined);
  const q = ncParam(conn);
  useEffect(() => {
    if (!token || !enabled) { setInfo(undefined); return; }
    let live = true;
    setInfo(undefined);
    api<MeetingInfo>(`/nextcloud/talk/meeting/${token}${q}`).then((i) => live && setInfo(i)).catch(() => live && setInfo(null));
    return () => { live = false; };
  }, [token, enabled, q]);
  return info;
}

/** Copies to the clipboard and says so the way the rest of the app does ("Copied …"). */
export function useCopy() {
  const toast = useToast();
  return (text: string, what: string) => navigator.clipboard.writeText(text).then(
    () => toast({ message: t("Copied {what}", { what }) }), () => toast({ kind: "error", message: t("Could not copy {what}", { what }) }));
}
/** The small copy button of the event panel. */
export function CopyPassword({ password }: { password: string }) {
  const copy = useCopy();
  return <IconButton icon="copy" label={t("Copy the password")} onClick={() => { copy(password, t("the password")); }} />;
}

/**
 * The one question before a meeting comes off an event, whether by "Remove meeting…" in the editor or by deleting the event:
 * the conversation in Talk can stay or go. Null: Cancel (nothing happens).
 */
export function useAskAboutConversation() {
  const dialog = useDialog();
  // the conversation is named, so it is clear which one would go
  return (title: string, deleting: boolean, conversation: string) => dialog.choose<"keep" | "delete">({
    title: deleting ? t("Delete “{title}”?", { title }) : t("Remove the Talk meeting from “{title}”?", { title }),
    message: deleting ? t("The event is deleted from the calendar on the server. The conversation “{conversation}” in Talk can stay, or you can delete it with its chat and files for everyone in it.", { conversation })
      : t("The link and password come off the event. The conversation “{conversation}” in Talk can stay, or you can delete it with its chat and files for everyone in it.", { conversation }),
    choices: [{ value: "delete", label: t("Delete the conversation"), danger: true }, { value: "keep", label: t("Keep the conversation") }],
  });
}

/** The meeting in the editor's Location: what it is, its link, and what can be done with it. `url` null: made when you save. */
export function MeetingCard({ url, children }: { url: string | null; children?: React.ReactNode }) {
  return (
    <div className="talk-card">
      <Icon name="video" size={18} />
      <div className="talk-card-text">
        <b>{t("Nextcloud Talk meeting")}</b>
        <span className="hint">{url ? shortLink(url) : t("The link is made when you save")}</span>
      </div>
      <div className="talk-card-actions">{children}</div>
    </div>
  );
}

/**
 * Who can join, the password and the lobby, for a new meeting or one you moderate. `lobbyAt` is the start time as shown, null
 * for an all-day event (no lobby). `exists`: the conversation is there already; `knownPassword`: its password, when the event has it.
 */
export function MeetingOptions({ value: v, onChange, options, lobbyAt, exists = false, hasPassword = false, knownPassword = null }: {
  value: MeetingOpts; onChange: (v: MeetingOpts) => void; options: TalkOptions | null; lobbyAt: string | null; exists?: boolean; hasPassword?: boolean; knownPassword?: string | null;
}) {
  const copy = useCopy();
  const forced = !!options?.forcePasswords;
  const set = (p: Partial<MeetingOpts>) => onChange({ ...v, ...p });
  const kept = v.password === undefined && hasPassword; // the password set before, unchanged
  const asking = typeof v.password === "string" || kept;
  return (
    <div className="talk-opts">
      <fieldset>
        <legend className="field-label">{t("Who can join")}</legend>
        <label className="check-row"><input type="radio" name="talk-who" checked={v.public} onChange={() => set({ public: true, ...(forced && !asking ? { password: newPassword() } : {}) })} /><span>{t("Anyone with the link, guests too")}</span></label>
        <label className="check-row"><input type="radio" name="talk-who" checked={!v.public} onChange={() => set({ public: false })} /><span>{t("Only people added in Talk")}</span></label>
        {!v.public && exists && <span className="hint">{t("Add them to the conversation in Talk.")}</span>}
      </fieldset>
      {v.public && (
        <div className="talk-pw" role="group" aria-label={t("Meeting password")}>
          <span className="field-label">{t("Meeting password")}</span>
          {kept ? (
            <div className="talk-pw-row"><Icon name="lock" size={15} /><span className="talk-pw-state">{t("Password is set")}</span>
              {knownPassword && <button type="button" className="btn sm" aria-label={t("Copy the password")} onClick={() => copy(knownPassword, t("the password"))}><Icon name="copy" size={14} /> {t("Copy")}</button>}
              <button type="button" className="btn sm" onClick={() => set({ password: newPassword() })}>{t("New password")}</button>
              {!forced && <button type="button" className="btn sm danger" aria-label={t("Remove the password")} onClick={() => set({ password: null })}>{t("Remove")}</button>}
            </div>
          ) : typeof v.password === "string" ? (
            <div className="talk-pw-row"><Icon name="lock" size={15} />
              <input className="talk-pw-value" aria-label={t("Talk password")} readOnly value={v.password} onFocus={(e) => e.target.select()} />
              <button type="button" className="btn sm" aria-label={t("Copy the password")} onClick={() => copy(v.password as string, t("the password"))}><Icon name="copy" size={14} /> {t("Copy")}</button>
              {hasPassword
                ? <button type="button" className="btn sm" onClick={() => set({ password: undefined })}>{t("Undo")}</button>
                : <>
                  <button type="button" className="btn sm" onClick={() => set({ password: newPassword() })}>{t("New password")}</button>
                  {!forced && <button type="button" className="btn sm danger" aria-label={t("Remove the password")} onClick={() => set({ password: null })}>{t("Remove")}</button>}
                </>}
            </div>
          ) : (
            <div className="talk-pw-row"><Icon name="lock" size={15} /><span className="talk-pw-state">{hasPassword ? t("The password is taken away when you save") : t("No password")}</span>
              {hasPassword
                ? <button type="button" className="btn sm" onClick={() => set({ password: undefined })}>{t("Undo")}</button>
                : <button type="button" className="btn sm" onClick={() => set({ password: newPassword() })}>{t("Add password")}</button>}
            </div>
          )}
          {forced && <span className="hint">{t("This Nextcloud needs a password for meetings anyone can join.")}</span>}
        </div>
      )}
      {lobbyAt && (!options || options.lobby) && (
        <label className="check-row talk-lobby"><input type="checkbox" checked={v.lobby} onChange={(e) => set({ lobby: e.target.checked })} />
          <span>{t("Guests wait in the lobby until the meeting starts at {time}", { time: lobbyAt })}<span className="hint">{t("Moderators can let them in earlier.")}</span></span></label>
      )}
    </div>
  );
}

/** Space for the options while Talk is asked about them, so the editor does not jump when they come. */
export function MeetingOptionsLoading() {
  return <div className="talk-skel"><Skeleton label={t("Loading the meeting’s settings")} lines={5} /></div>;
}
