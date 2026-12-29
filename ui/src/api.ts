import { fmtMediumDate, fmtShortDate, fmtTime } from "./format.ts";
import { N_, fmtNumber, lang, serverText, t } from "./i18n.ts";
import { ownPath } from "./folderDrag.ts";
import { parseAnswer, plainAddress } from "./bidi.ts";
/**
 * Sent with every request the page makes to the app: in the desktop app, a request that changes something and isn't JSON
 * (an upload, a POST with no body) is taken only with it, since a page that isn't the app's can't add it.
 */
export const APP_HEADER = "x-brevduva-app";
export async function api<T>(path: string, init?: RequestInit): Promise<T> {
  // Only declare JSON when there is a body: an empty body with a JSON content-type is refused.
  const headers: Record<string, string> = init?.body != null ? { "content-type": "application/json", [APP_HEADER]: "1" } : { [APP_HEADER]: "1" };
  const r = await fetch(`/api${path}`, { ...init, headers });
  if (!r.ok) {
    const body = await r.json().catch(() => ({}));
    throw new Error(serverText(body.error ?? r.statusText));
  }
  return r.status === 204 ? (undefined as T) : parseAnswer(await r.text());
}

/** Whether the server's live updates (/api/events) are flowing: while they are, nothing needs to poll. */
export const liveEvents = { open: false };
/** Ask the open list, conversation and banners to reload; several asks within a moment become one. */
let refreshTimer: ReturnType<typeof setTimeout> | undefined;
export const refreshSoon = (ms = 300) => { clearTimeout(refreshTimer); refreshTimer = setTimeout(() => window.dispatchEvent(new Event("brevduva:refresh")), ms); };

export interface Folder {
  id: string; accountId: string; path: string; delimiter: string | null; name: string; specialUse: string | null;
  selectable: boolean; total: number; unseen: number; syncing: boolean; syncError: string | null; queued?: boolean; olderOnServer?: number;
  /** when the copy of this folder was last brought up to date with the server */
  lastSyncedAt?: string | null;
  /** "personal", or someone else's ("other": shared by sharedOwner; "shared": a shared namespace). */
  namespace?: "personal" | "other" | "shared"; sharedOwner?: string | null;
  /** IMAP rights in a shared folder (RFC 4314), null when everything is allowed. */
  rights?: string | null;
  /** The prefix the server keeps your own folders under ("INBOX." on Courier, Cyrus and many hosting setups), on the
   * folders that sit under it: the top of the folder list, so "INBOX.Projects" is "Projects" at the top. */
  prefix?: string;
}
/** Whether a folder allows these IMAP rights: w = flags, s = read state, i = add mail, t+e = delete/move away, k = subfolders. */
export const can = (f: { rights?: string | null } | null | undefined, rights: string) => !f?.rights || [...rights].every((r) => f.rights!.includes(r));
export const isShared = (f: { namespace?: string } | null | undefined) => !!f?.namespace && f.namespace !== "personal";
export interface Addr { name: string; address: string }
export interface MessageItem {
  id: string; uid: string; subject: string; fromName: string; fromAddr: string; date: string;
  seen: boolean; flagged: boolean; answered: boolean; hasAttachments: boolean; labels?: string[]; accountId?: string; accountName?: string;
  /** Bytes on the mail server */
  size?: number;
  /** The start of the message's text, when asked for (`preview=1`; a conversation's messages always) and this computer keeps the text */
  preview?: string;
  /** Conversation mode only */
  threadId?: string | null; count?: number; unseenCount?: number; names?: string[];
  /** Search results only */
  folderId?: string; folderName?: string;
  /** Its conversation is muted: new mail in it skips the Inbox (only sent when true) */
  muted?: boolean;
  /** Mail from a person whose sender your mail server could not confirm: anyone can write the address (only sent when true) */
  unverified?: boolean;
  /** Who it was sent to: its first To and then Cc addresses (at most 5; only sent when there are any) */
  toList?: Addr[];
  /** How many more To and Cc addresses than toList holds (only sent when some) */
  toMore?: number;
}
export type SignatureStatus = "valid" | "untrusted" | "mismatch" | "expired" | "invalid" | "unknown-key";
export interface SecurityInfo {
  /** revocationUnchecked: a valid S/MIME signature whose certificate was not checked for revocation (nothing is asked
   *  over the network; only macOS knows of revoked certificates without asking). Sent only when true. */
  signature?: { protocol: "pgp" | "smime"; status: SignatureStatus; message: string; canSave?: boolean; revocationUnchecked?: boolean; signer?: { name: string; email: string; fingerprint: string; emails: string[] } };
  /** authenticated: false when nothing proves the decrypted content is unchanged from the sender (S/MIME without their signature). */
  encryption?: { protocol: "pgp" | "smime"; status: "decrypted" | "no-key" | "failed"; message: string; authenticated?: boolean };
}
export interface MessageFull extends MessageItem {
  security?: SecurityInfo | null;
  auth?: { spf: string; dkim: string; dmarc: string; present: boolean } | null;
  warnings?: { kind: string; level: "bad" | "warn"; message: string }[];
  hasInvite?: boolean;
  folderId: string; to: Addr[]; cc: Addr[]; messageId: string | null; references: string[]; replyTo: Addr[];
  /** Your addresses the server delivered it to (Delivered-To, X-Original-To). */
  deliveredTo?: string[];
  /** Someone else's address a server forwarded this from to you (an Exchange forwarding rule, say). */
  forwardedFrom?: string;
  /** How to leave the mailing list this came from: the service posts for you (one-click), mails the list, or you open its page. */
  unsubscribe?: { method: "one-click" | "mail" | "link"; target: string } | null;
  /** The mailing list's posting address (List-Post), for "Reply to list". */
  listPost?: string | null;
  /** The sender asked for a read receipt to this address, and it has not been answered yet. */
  receiptTo?: string | null;
  /** Whether "always show images from this sender" may apply (not in Junk, sender checks passed, content verified). */
  imagesTrustable?: boolean;
  html: string | null; hasRemoteImages: boolean; text: string;
  /** Remote images were removed because the content is not verified (they cannot be loaded at all). */
  remoteBlocked?: boolean;
  attachments: { idx: number; filename: string; contentType: string; size: number }[];
}
export interface ListPage {
  items: MessageItem[]; next: { v?: string; date: string; id: string } | null;
  total?: number; capped?: boolean; partial?: boolean; notes?: string[];
  index?: { enabled: boolean; indexed: number; total: number };
  /** Search only: older mail on the server is still being searched; an event ("search") says when it is done. */
  pulling?: boolean;
}
export interface SearchState { q: string; scope: "all" | "folder"; text: boolean; onScope: (s: "all" | "folder") => void; onText: (t: boolean) => void; onClear: () => void }

/** The standard folders' names, as the app says them (translated: i18n.ts). */
const SPECIAL_NAMES: Record<string, string> = {
  "\\Inbox": N_("Inbox"), "\\Sent": N_("Sent"), "\\Drafts": N_("Drafts"), "\\Archive": N_("Archive|folder"), "\\Junk": N_("Junk"), "\\Trash": N_("Trash"),
};
/** The English names servers give the standard folders: these show in the app's language; a name of the person's own stays. */
const STANDARD = /^(inbox|sent|sent (items|messages|mail)|drafts?|archives?|junk|junk (e-?mail|mail)|spam|bulk mail|trash|deleted (items|messages))$/i;
/** A standard name in capitals reads as a word: "SPAM" is shown as "Spam" (the folder keeps its name on the server). */
const calm = (name: string) => (name !== "INBOX" && name === name.toUpperCase() && STANDARD.test(name.trim()) ? name.charAt(0) + name.slice(1).toLowerCase() : name);
/** A folder's own name as shown: the Inbox always as "Inbox" (most servers call it INBOX), and in Swedish the other
 *  standard folders in Swedish ("Skickat"); any other as the server names it. */
export const folderName = (f: { name: string; specialUse: string | null }) => {
  if (f.specialUse === "\\Inbox") return t("Inbox");
  if (lang() !== "sv") return calm(f.name);
  const std = f.specialUse ? SPECIAL_NAMES[f.specialUse] : undefined;
  return std && STANDARD.test(f.name.trim()) ? t(std) : calm(f.name);
};
/** "Clients/Acme": a folder's full path, shown the same way whatever separator the server uses. */
export const folderPath = (f: { path: string; delimiter: string | null; specialUse: string | null; prefix?: string }) => {
  if (f.specialUse === "\\Inbox") return t("Inbox");
  const parts = ownPath(f).split(f.delimiter || "/").filter(Boolean);
  if (lang() === "sv" && parts.length === 1 && f.specialUse && SPECIAL_NAMES[f.specialUse] && STANDARD.test(parts[0]!)) return t(SPECIAL_NAMES[f.specialUse]!);
  return parts.map(calm).join("/");
};
const SPECIAL = ["\\Inbox", "\\Drafts", "\\Sent", "\\Archive", "\\Junk", "\\Trash"];
/** Folders in the order people expect: the standard ones first, then the rest by path, so subfolders sit under their parents. */
const folderCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" }); // (one collator: localeCompare with options builds a new one per comparison)
export const sortFolders = <T extends { path: string; delimiter: string | null; specialUse: string | null; prefix?: string }>(list: T[]) =>
  list.map((f) => { const r = SPECIAL.indexOf(f.specialUse ?? ""); return { f, r: r < 0 ? 99 : r, p: folderPath(f) }; })
    .sort((a, b) => a.r - b.r || folderCollator.compare(a.p, b.p)).map((x) => x.f);

export const fmtAddr = (a: Addr) => (a.name ? `${a.name} <${a.address}>` : a.address);
/** "1.5 MB", "1023 KB" ("1,5 MB", "1 023 kB" in Swedish). */
export const fmtSize = (n: number) => {
  const sv = lang() === "sv";
  if (n > 1048576) { const mb = (n / 1048576).toFixed(1); return `${sv ? mb.replace(".", ",") : mb} MB`; }
  const kb = Math.max(1, Math.round(n / 1024));
  return sv ? `${fmtNumber(kb)} kB` : `${kb} KB`;
};
// Dates go through format.ts, which keeps one formatter per shape (one per list row would be slow).
let today = { from: 0, to: -1, year: 0 }; // today's span in local time, worked out again once it has passed
export function fmtDate(iso: string) {
  const d = new Date(iso), t = d.getTime(), now = Date.now();
  if (Number.isNaN(t)) return "Invalid Date"; // (what toLocaleDateString said; format() would throw)
  if (now < today.from || now >= today.to) { const n = new Date(now); today = { from: new Date(n.getFullYear(), n.getMonth(), n.getDate()).getTime(), to: new Date(n.getFullYear(), n.getMonth(), n.getDate() + 1).getTime(), year: n.getFullYear() }; }
  if (t >= today.from && t < today.to) return fmtTime(d);
  if (d.getFullYear() === today.year) return fmtShortDate(d);
  return fmtMediumDate(d);
}

/** "Re: Fwd: Topic" -> "Topic" (conversation titles). */
export const stripSubject = (s: string) => s.replace(/^\s*((re|fwd?|aw|sv|vs|wg)(\[\d+\])?\s*:\s*)+/i, "").trim() || s;
export const initials = (name: string) => {
  const parts = name.replace(/[<>"@.]/g, " ").trim().split(/\s+/).filter(Boolean);
  return ((parts[0]?.[0] ?? "?") + (parts.length > 1 ? parts[parts.length - 1]![0] : "")).toUpperCase();
};
export const avatarColor = (key: string) => {
  let h = 0;
  for (const ch of key.toLowerCase()) h = (h * 31 + ch.charCodeAt(0)) % 360;
  return `hsl(${h} 42% 32%)`; // dark enough for white initials at 4.5:1 on every hue (WCAG AA)
};

export const escapeHtml = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));
/** Plain text -> simple HTML paragraphs (blank line = new paragraph, newline = <br>). */
export const textToHtml = (t: string) => (t.trim() ? t.split(/\n{2,}/).map((p) => `<p>${escapeHtml(p).replace(/\n/g, "<br>")}</p>`).join("") : "<p></p>");
export const htmlToPlain = (h: string) => new DOMParser().parseFromString(h, "text/html").body.textContent ?? "";

export type SortKey = "date_desc" | "date_asc" | "from" | "subject" | "size";
export type FilterKey = "all" | "unread" | "starred" | "attachments";
/** Shown with t(SORT_LABELS[k]). */
export const SORT_LABELS: Record<SortKey, string> = { date_desc: N_("Newest first"), date_asc: N_("Oldest first"), from: N_("Sender A–Z"), subject: N_("Subject A–Z"), size: N_("Largest first") };
/** Shown with t(FILTER_LABELS[k]). */
export const FILTER_LABELS: Record<FilterKey, string> = { all: N_("All"), unread: N_("Unread"), starred: N_("Starred"), attachments: N_("Attachments") };

export interface UploadedFile { id: string; filename: string; contentType: string; size: number }
/** A whole message attached to a new one ("forward as attachment") looks like an upload whose id names the message. */
export const messageAttachment = (m: { id: string; subject: string; size?: number }): UploadedFile =>
  ({ id: `msg:${m.id}`, filename: emlName(m.subject), contentType: "message/rfc822", size: m.size ?? 0 });
export const emlName = (subject: string) => `${(plainAddress(subject) || "message").replace(/[\\/:*?"<>|\r\n\t]+/g, "_").trim().slice(0, 80) || "message"}.eml`;
/** How the send and draft requests refer to an attachment: an upload, or a message fetched from the mail server. */
export const attachmentRef = (a: { id: string; filename: string }) =>
  a.id.startsWith("msg:") ? { messageId: a.id.slice(4), filename: a.filename } : { uploadId: a.id, filename: a.filename };
/** Upload one file with progress (fetch cannot report upload progress). */
export function uploadFile(file: File, onProgress: (fraction: number) => void): { promise: Promise<UploadedFile>; abort: () => void } {
  const xhr = new XMLHttpRequest();
  const promise = new Promise<UploadedFile>((resolve, reject) => {
    xhr.open("POST", "/api/uploads");
    xhr.setRequestHeader(APP_HEADER, "1");
    xhr.upload.onprogress = (e) => e.lengthComputable && onProgress(e.loaded / e.total);
    xhr.onload = () => {
      try {
        const j = JSON.parse(xhr.responseText || "{}");
        xhr.status >= 200 && xhr.status < 300 ? resolve(j) : reject(new Error(j.error ? serverText(j.error) : t("Upload failed ({status})", { status: xhr.status })));
      } catch { reject(new Error(t("Upload failed"))); }
    };
    xhr.onerror = () => reject(new Error(t("Upload failed: network error")));
    xhr.onabort = () => reject(new Error(t("Upload cancelled")));
    const fd = new FormData(); fd.append("file", file, file.name);
    xhr.send(fd);
  });
  return { promise, abort: () => xhr.abort() };
}

export type BulkAction = "read" | "unread" | "star" | "unstar" | "move" | "copy" | "delete" | "spam" | "notspam" | "snooze" | "label" | "unlabel";
/** `forever`: the messages were deleted for good, not moved to Trash. A missing `undo` doesn't mean that: offline there is none. */
export const bulk = (body: Record<string, unknown>) =>
  api<{ affected: number; undo: string | null; forever?: boolean }>("/messages/bulk", { method: "POST", body: JSON.stringify(body) });
/** Mute (or unmute) the conversations of these messages; muting archives them. `undo` moves them back (with undoMove). */
export const muteThreads = (messageIds: string[], muted: boolean) =>
  api<{ muted: boolean; threads: number; archived: number; undo: string | null }>("/threads/mute", { method: "POST", body: JSON.stringify({ messageIds, muted }) });
export const undoMove = (token: string) => api<{ restored: number }>(`/undo/${token}`, { method: "POST" });

export const isEmail = (s: string) => /^[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+$/.test(s);
/** One recipient for the To field from a contact's name and address ("Name <address>"), or "" when the address isn't
 * one. A card's name and address are whatever its book says (a shared book, an imported file): a comma, semicolon or
 * angle bracket in them would add recipients of their own, so the name loses them and such an address is left out. */
export function recipientOf(name: string, email: string): string {
  const address = email.trim();
  if (!isEmail(address) || /[,;"]/.test(address)) return "";
  const n = name.replace(/[<>,;"\u0000-\u001f\u007f]/g, " ").replace(/\s+/g, " ").trim();
  return n ? `${n} <${address}>` : address;
}
/** Split at commas and semicolons, except inside a quoted name ("Berg, Anna" <a@b.c>) or angle brackets. */
function splitRecipients(s: string): string[] {
  const out: string[] = [];
  let cur = "", quoted = false, angled = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i]!;
    if (quoted && c === "\\" && i + 1 < s.length) { cur += c + s[++i]; continue; }
    if (c === '"' && !angled) quoted = !quoted;
    else if (c === "<" && !quoted) angled = true;
    else if (c === ">" && !quoted) angled = false;
    else if ((c === "," || c === ";") && !quoted && !angled) { out.push(cur); cur = ""; continue; }
    cur += c;
  }
  out.push(cur);
  return out;
}
/** "Anna <a@b.c>, d@e.f" -> list of entries; entries that are not an address are flagged invalid. */
export function parseRecipients(s: string): { raw: string; label: string; address: string; valid: boolean }[] {
  // (an address copied from a page or an old draft may carry direction characters: what is shown is what is sent to)
  return splitRecipients(plainAddress(s)).map((x) => x.trim()).filter(Boolean).map((raw) => {
    // one <...> at most: with two, the server would deliver to a different one than the chip shows, so it is not an address
    const m = raw.match(/^([^<>]*)<([^<>]+)>$/);
    const address = (m ? m[2]! : raw).trim(), name = m ? m[1]!.trim().replace(/^"([\s\S]*)"$/, "$1").replace(/\\(.)/g, "$1").trim() : "";
    return { raw, label: name || address, address, valid: isEmail(address) };
  });
}
