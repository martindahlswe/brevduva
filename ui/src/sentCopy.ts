import { t } from "./i18n.ts";
import { folderPath, sortFolders } from "./api.ts";

/** A toast as ui.tsx shows it (kept here so this file stays free of the page's components, for the tests). */
type ToastInput = { message: string; kind?: "info" | "error" | "success"; ttl?: number };

/** The core's word that a sent message's copy couldn't go to its sender address's own Sent folder (a shared mailbox's). */
export interface SentCopyEvent { type: "sentCopy"; accountId: string; folder: string; reason: "missing" | "rights" | "failed" | string; saved: boolean }

/** The short note shown for it: where the copy is (your own Sent, or nowhere when you have none) and why. */
export function sentCopyNote(e: SentCopyEvent): ToastInput {
  const why = e.reason === "missing" ? t("that folder isn't on the server")
    : e.reason === "rights" ? t("you may not add mail to that folder")
    : t("the server didn't take it");
  return e.saved
    ? { kind: "info", ttl: 12000, message: t("Sent. The copy is in your own Sent folder, not in {folder}: {why}.", { folder: e.folder, why }) }
    : { kind: "info", ttl: 20000, message: t("Sent, but no copy was saved: {why} ({folder}).", { folder: e.folder, why }) };
}

type FolderLike = { path: string; delimiter: string | null; specialUse: string | null; selectable: boolean; namespace?: string; rights?: string | null };

/**
 * The folders a sender address may keep its sent mail in, for the "Save sent copies in" menu: your own Sent first (the
 * value ""), then every folder that can hold mail and that you may add mail to, but not your own Inbox, Drafts, Junk
 * and Trash. One set now that is gone (or may no longer be written to) stays in the menu, marked, so the menu shows
 * what is set.
 */
export function sentFolderChoices(folders: FolderLike[], current?: string): { value: string; label: string }[] {
  const skip = new Set(["\\Inbox", "\\Sent", "\\Drafts", "\\Junk", "\\Trash"]);
  const ok = (f: FolderLike) => f.selectable && (!f.rights || f.rights.includes("i")) && !(f.namespace !== "other" && f.namespace !== "shared" && f.specialUse && skip.has(f.specialUse));
  const out = [{ value: "", label: t("Your own Sent folder") }];
  for (const f of sortFolders(folders.filter(ok))) out.push({ value: f.path, label: folderPath(f) });
  if (current && !out.some((o) => o.value === current)) out.push({ value: current, label: t("{folder} (can't be used now)", { folder: current }) });
  return out;
}
