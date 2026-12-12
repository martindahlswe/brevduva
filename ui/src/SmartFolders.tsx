import { useEffect, useMemo, useState } from "react";
import { api, type Folder } from "./api.ts";
import { Icon, type IconName } from "./icons.tsx";
import { usePref } from "./prefs.ts";

/**
 * The smart folders: every account's starred mail, and every account's unread mail, each as one list (like All inboxes,
 * through the same listing: `/unified/messages?scope=`). Their folder ids are "unified:starred" and "unified:unread";
 * Settings > Reading can hide each.
 */
export type SmartScope = "starred" | "unread";
const SMART: { scope: SmartScope; name: string; icon: IconName; pref: "smartStarred" | "smartUnread" }[] = [
  { scope: "starred", name: "Starred", icon: "star", pref: "smartStarred" },
  { scope: "unread", name: "Unread", icon: "mail", pref: "smartUnread" },
];

/** The smart folder a folder id names, or null. */
export const smartScope = (id: string | null | undefined): SmartScope | null =>
  id === "unified:starred" ? "starred" : id === "unified:unread" ? "unread" : null;
/** All inboxes or a smart folder: lists across accounts. */
export const acrossAccounts = (id: string | null | undefined) => id === "unified" || !!smartScope(id);

type Counts = Record<SmartScope, number>;
let lastCounts: Counts | null = null;

/** How many messages each smart folder holds, fetched again whenever `version` changes (the folder counts did). */
export function useSmartCounts(version: unknown): Counts | null {
  const [counts, setCounts] = useState<Counts | null>(lastCounts);
  useEffect(() => {
    let live = true;
    const t = setTimeout(() => api<Counts>("/unified/counts").then((c) => { lastCounts = c; if (live) setCounts(c); }).catch(() => {}), 150);
    return () => { live = false; clearTimeout(t); };
  }, [version]);
  return counts;
}

/** The folder a smart folder's list is shown as (the same object while nothing in it changed, so the list doesn't redraw). */
export function useSmartFolder(id: string | null, accountId: string, counts: Counts | null): Folder | undefined {
  const scope = smartScope(id);
  const n = scope ? counts?.[scope] ?? 0 : 0;
  return useMemo(() => {
    if (!scope) return undefined;
    const d = SMART.find((s) => s.scope === scope)!;
    return { id: id!, accountId, path: "", delimiter: null, name: d.name, specialUse: null, selectable: true, syncing: false, syncError: null,
      total: n, unseen: scope === "unread" ? n : 0 };
  }, [scope, id, accountId, n]);
}

/** The sidebar's entries for the smart folders that are switched on. */
export function SmartFolders({ activeId, counts, onOpen }: { activeId: string | null; counts: Counts | null; onOpen: (id: string) => void }) {
  const [starred] = usePref("smartStarred");
  const [unread] = usePref("smartUnread");
  const shown = SMART.filter((s) => (s.pref === "smartStarred" ? starred : unread));
  if (!shown.length) return null;
  return (
    <div className="nav-views" aria-label="Smart folders">
      {shown.map((s) => {
        const id = `unified:${s.scope}`, n = counts?.[s.scope] ?? 0;
        return (
          <button key={s.scope} className={`nav-item${activeId === id ? " active" : ""}`} aria-current={activeId === id ? "page" : undefined} onClick={() => onOpen(id)}
            title={s.scope === "starred" ? "Starred mail in every account" : "Unread mail in every account (not Junk, Trash, Sent or Drafts)"}>
            <Icon name={s.icon} size={16} /><span className="nav-name">{s.name}</span>{n > 0 && <span className="nav-count">{n.toLocaleString()}</span>}
          </button>
        );
      })}
    </div>
  );
}
