import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { IconButton, useToast } from "./ui.tsx";
import type { TalkOptions } from "./integrations.ts";

/**
 * A Talk meeting on an event: who can join, a password, the lobby. Talk keeps these on the conversation and never gives a password
 * back once it is set, so a new password can go into the event's notes (`Talk password: …`), where the attendees find it.
 */
export interface MeetingInfo { token: string; name: string; url: string; public: boolean; hasPassword: boolean; lobby: boolean; lobbyTimer: number; canModerate: boolean; canDelete: boolean; eventRoom: boolean }
/** What the editor will set: `password` is a new one (a string), none (null), or, on a meeting that exists, unchanged (undefined). */
export interface MeetingOpts { public: boolean; password: string | null | undefined; inNotes: boolean; lobby: boolean }

/** The conversation's token from its link (…/call/<token>). */
export const talkToken = (link: string) => /\/call\/([a-z0-9]{4,64})/i.exec(link)?.[1] ?? null;

const PW_LINE = /^Talk password: (\S+)[ \t]*$/m;
export const passwordIn = (notes: string) => PW_LINE.exec(notes)?.[1] ?? null;
export const withoutPassword = (notes: string) => notes.replace(/\n*^Talk password: \S+[ \t]*$/m, "").replace(/^\n+/, "").trim();
export function withPassword(notes: string, password: string) {
  const line = `Talk password: ${password}`;
  return PW_LINE.test(notes) ? notes.replace(PW_LINE, line) : `${notes.trim()}${notes.trim() ? "\n\n" : ""}${line}`;
}
/** The link goes in the location, or under the notes when there is a place already; either way "Join meeting" shows. */
export const withLink = (location: string, notes: string, url: string): [string, string] =>
  location.trim() ? [location, `${notes.trim()}${notes.trim() ? "\n\n" : ""}Talk meeting: ${url}`] : [url, notes];
export const withoutLink = (location: string, notes: string, url: string): [string, string] =>
  [location.replace(url, "").trim(), withoutPassword(notes.replace(`Talk meeting: ${url}`, "")).trim()];

/** A password that is easy to read out and type: three groups of five, with upper and lower case letters and digits. */
export function newPassword(): string {
  const set = "ABCDEFGHJKMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789"; // nothing that looks like something else (0/O, 1/l/I)
  for (;;) {
    const n = crypto.getRandomValues(new Uint32Array(15));
    const s = Array.from(n, (x) => set[x % set.length]).join("");
    if (/[A-Z]/.test(s) && /[a-z]/.test(s) && /\d/.test(s)) return `${s.slice(0, 5)}-${s.slice(5, 10)}-${s.slice(10)}`;
  }
}

/** A meeting's settings as Talk has them; null while loading or when Talk cannot say (not in it, gone, Talk off). */
export function useMeetingInfo(token: string | null, enabled: boolean): MeetingInfo | null | undefined {
  const [info, setInfo] = useState<MeetingInfo | null | undefined>(undefined);
  useEffect(() => {
    if (!token || !enabled) { setInfo(undefined); return; }
    let live = true;
    setInfo(undefined);
    api<MeetingInfo>(`/nextcloud/talk/meeting/${token}`).then((i) => live && setInfo(i)).catch(() => live && setInfo(null));
    return () => { live = false; };
  }, [token, enabled]);
  return info;
}

export function CopyPassword({ password }: { password: string }) {
  const toast = useToast();
  return <IconButton icon="copy" label="Copy the password" onClick={() => { navigator.clipboard.writeText(password).then(() => toast({ message: "Password copied" }), () => toast({ kind: "error", message: "Could not copy the password" })); }} />;
}

/** Who can join, the password and the lobby, for a new meeting or one you moderate. `startTime` is null for an all-day event (no lobby). */
export function MeetingOptions({ value: v, onChange, options, startTime, hasPassword = false }: {
  value: MeetingOpts; onChange: (v: MeetingOpts) => void; options: TalkOptions | null; startTime: string | null; hasPassword?: boolean;
}) {
  const forced = !!options?.forcePasswords;
  const set = (p: Partial<MeetingOpts>) => onChange({ ...v, ...p });
  const kept = v.password === undefined && hasPassword; // the password set before, unchanged
  const asking = typeof v.password === "string" || kept;
  return (
    <div className="talk-opts">
      <fieldset>
        <legend className="field-label">Who can join</legend>
        <label className="check-row"><input type="radio" name="talk-who" checked={v.public} onChange={() => set({ public: true, ...(forced && !asking ? { password: newPassword() } : {}) })} /><span>Anyone with the link (guests too)</span></label>
        <label className="check-row"><input type="radio" name="talk-who" checked={!v.public} onChange={() => set({ public: false })} /><span>Only people added in Talk</span></label>
        {!v.public && <span className="hint">Add them to the conversation in Talk.</span>}
      </fieldset>
      {v.public && (
        <div className="talk-pw">
          {kept ? (
            <div className="row"><Icon name="lock" size={15} /><span>Password is set</span>
              <button type="button" className="btn sm" onClick={() => set({ password: newPassword() })}>Change…</button>
              {!forced && <button type="button" className="btn link" aria-label="Remove the password" onClick={() => set({ password: null })}>Remove</button>}</div>
          ) : (
            <label className="check-row"><input type="checkbox" checked={asking} disabled={forced}
              onChange={(e) => set({ password: e.target.checked ? newPassword() : null })} />
              <span>Ask for a password{forced ? " (this Nextcloud needs one)" : ""}</span></label>
          )}
          {!kept && hasPassword && v.password === null && <span className="hint">The password is taken away when you save.</span>}
          {typeof v.password === "string" && (
            <>
              <div className="row talk-pw-value">
                <input aria-label="Talk password" readOnly value={v.password} onFocus={(e) => e.target.select()} />
                <CopyPassword password={v.password} />
                <IconButton icon="refresh" label="New password" onClick={() => set({ password: newPassword() })} />
                {hasPassword && <button type="button" className="btn link" onClick={() => set({ password: undefined })}>Keep the old one</button>}
              </div>
              <label className="check-row"><input type="checkbox" checked={v.inNotes} onChange={(e) => set({ inNotes: e.target.checked })} /><span>Put the password in the event's notes</span></label>
              <span className="hint">Talk never shows a password again after it's set.</span>
            </>
          )}
        </div>
      )}
      {startTime && (!options || options.lobby) && (
        <label className="check-row"><input type="checkbox" checked={v.lobby} onChange={(e) => set({ lobby: e.target.checked })} />
          <span>Everyone but moderators waits in the lobby until {startTime}</span></label>
      )}
    </div>
  );
}
