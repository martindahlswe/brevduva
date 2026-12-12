import { useCallback, useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api, bulk, folderPath, type BulkAction, type Folder, type MessageFull } from "./api.ts";
import { load as cload } from "./cache.ts";
import { Reader } from "./Reader.tsx";
import { whenLabel } from "./schedule.tsx";
import { useToast } from "./ui.tsx";
import type { ComposeInit } from "./Compose.tsx";
import { openWindow, tellChanged, tellDone } from "./popout.ts";
import { t } from "./i18n.ts";

/** What an action did, in words (as the list says it). */
function said(action: BulkAction, target: Folder | undefined, undo: string | null, extra: Record<string, unknown>) {
  if (action === "move") return target?.specialUse === "\\Archive" ? t("Archived") : target ? t("Moved to {folder}", { folder: folderPath(target) }) : t("Moved to the folder");
  if (action === "copy") return target ? t("Copied to {folder}", { folder: folderPath(target) }) : t("Copied to the folder");
  if (action === "delete") return undo ? t("Moved to Trash") : t("Deleted forever");
  if (action === "spam") return t("Reported as spam");
  if (action === "notspam") return t("Moved to Inbox");
  if (action === "snooze") return t("Snoozed until {when}", { when: whenLabel(new Date(String(extra.until))) });
  return "";
}

/**
 * A message in a window of its own (popout.ts openMessageWindow: "Open in new window", or a double-click in the list).
 * The page is the reader and nothing else. Reply and forward open the composer in its window; archiving, moving or
 * deleting the message closes this one, and the app's window says what happened, with Undo.
 */
export function MessageWindow({ id }: { id: string }) {
  const toast = useToast();
  const [accounts, setAccounts] = useState<AccountSummary[] | null>(null);
  const [folders, setFolders] = useState<Folder[]>([]);
  const [message, setMessage] = useState<MessageFull | null>(null);
  const [err, setErr] = useState("");

  useEffect(() => { document.documentElement.classList.add("message-solo-page"); }, []);
  useEffect(() => {
    (async () => {
      try {
        const [acc, m] = await Promise.all([api<AccountSummary[]>("/accounts"), cload<MessageFull>(`/messages/${id}`)]);
        const lists = await Promise.all(acc.map((a) => cload<Folder[]>(`/accounts/${a.id}/folders`).catch(() => [] as Folder[])));
        setAccounts(acc); setFolders(lists.flat()); setMessage(m);
        document.title = m.subject || t("(no subject)");
      } catch (e: any) { setErr(e.message || t("This message could not be opened.")); }
    })();
  }, [id]);
  // Esc closes the window, as it closes the composer's
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented && !document.querySelector(".modal-backdrop, [role=menu]")) window.close(); };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  const onCompose = useCallback((init: ComposeInit) => {
    const w = openWindow({ w: 760, h: 640 });
    if (!w || !w.show(init)) { w?.cancel(); toast({ kind: "error", message: t("A window for the new message could not be opened.") }); }
  }, [toast]);
  // what leaves this message's folder closes the window; the app says what happened (with Undo) and reloads its list
  const act = useCallback(async (action: BulkAction, ids: string[], target?: Folder, extra: Record<string, unknown> = {}) => {
    try {
      const r = await bulk({ action, messageIds: ids, targetFolderId: target?.id, ...extra });
      const text = said(action, target, r.undo, extra);
      if (["move", "delete", "spam", "notspam", "snooze"].includes(action)) tellDone(text, r.undo);
      else { tellChanged(); if (text) toast({ message: text }); }
    } catch (e: any) { toast({ message: e.message, kind: "error" }); throw e; }
  }, [toast]);
  const close = useCallback(() => window.close(), []);

  if (err) return <div className="compose-solo-note"><p>{err}</p><button className="btn" onClick={close}>{t("Close")}</button></div>;
  if (!accounts || !message) return null;
  const folder = folders.find((f) => f.id === message.folderId);
  if (!folder) return <div className="compose-solo-note"><p>{t("This message is no longer in its folder.")}</p><button className="btn" onClick={close}>{t("Close")}</button></div>;
  return (
    <main className="message-solo">
      <div className="message-solo-drag" data-tauri-drag-region aria-hidden="true" />
      <Reader selection={{ messageId: message.id, threadId: null, item: message }} folder={folder} folders={folders} accounts={accounts}
        onChanged={tellChanged} onUnseen={tellChanged} onRemoved={close} onCompose={onCompose} act={act} onBack={close} onEmpty={close} />
    </main>
  );
}
