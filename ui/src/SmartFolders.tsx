import { useEffect, useMemo, useState } from "react";
import { N_, fmtNumber, t, useLang } from "./i18n.ts";
import { api, type Folder } from "./api.ts";
import { Icon, type IconName } from "./icons.tsx";
import { usePref } from "./prefs.ts";
import { smartScope, type SmartScope } from "./extras.ts";
import { useVips, VIP_FOLDER } from "./vips.tsx";

export { acrossAccounts, smartScope } from "./extras.ts";

/**
 * The smart folders: every account's starred mail, and every account's unread mail, each as one list (like All inboxes,
 * through the same listing: `/unified/messages?scope=`). Their folder ids are "unified:starred" and "unified:unread";
 * Settings > Reading can hide each.
 */
const SMART: { scope: SmartScope; name: string; icon: IconName; pref: "smartStarred" | "smartUnread" }[] = [
  { scope: "starred", name: N_("Starred"), icon: "star", pref: "smartStarred" },
  { scope: "unread", name: N_("Unread"), icon: "mail", pref: "smartUnread" },
];

type Counts = Record<SmartScope, number>;
let lastCounts: Counts | null = null;

/** How many messages each smart folder holds, fetched again whenever `version` changes (the folder counts did). */
export function useSmartCounts(version: unknown): Counts | null {
  const [counts, setCounts] = useState<Counts | null>(lastCounts);
  useEffect(() => {
    let live = true;
    const tm = setTimeout(() => api<Counts>("/unified/counts").then((c) => { lastCounts = c; if (live) setCounts(c); }).catch(() => {}), 150);
    return () => { live = false; clearTimeout(tm); };
  }, [version]);
  return counts;
}

/** The folder a smart folder's list is shown as (the same object while nothing in it changed, so the list doesn't redraw). */
export function useSmartFolder(id: string | null, accountId: string, counts: Counts | null): Folder | undefined {
  const scope = smartScope(id);
  const n = scope ? counts?.[scope] ?? 0 : 0;
  const lang = useLang();
  return useMemo(() => {
    if (!scope) return undefined;
    const d = SMART.find((s) => s.scope === scope)!;
    return { id: id!, accountId, path: "", delimiter: null, name: t(d.name), specialUse: null, selectable: true, syncing: false, syncError: null,
      total: n, unseen: scope === "unread" ? n : 0 };
  }, [scope, id, accountId, n, lang]);
}

/** The sidebar's entries for the smart folders that are switched on, with VIPs (once there are any) between Starred and Unread. */
export function SmartFolders({ activeId, counts, onOpen }: { activeId: string | null; counts: Counts | null; onOpen: (id: string) => void }) {
  const [starred] = usePref("smartStarred");
  const [unread] = usePref("smartUnread");
  const vips = useVips();
  const shown = SMART.filter((s) => (s.pref === "smartStarred" ? starred : unread));
  const hasVips = !!vips?.vips.length;
  if (!shown.length && !hasVips) return null;
  const vipItem = hasVips && (
    <button key="vips" className={`nav-item${activeId === VIP_FOLDER ? " active" : ""}${vips!.unseen > 0 ? " unread" : ""}`} aria-current={activeId === VIP_FOLDER ? "page" : undefined} title={t("Mail from your VIPs, in every account")} onClick={() => onOpen(VIP_FOLDER)}>
      <Icon name="user" size={16} /><span className="nav-name">{t("VIPs")}</span>{vips!.unseen > 0 && <span className="nav-count">{fmtNumber(vips!.unseen)}</span>}
    </button>
  );
  return (
    <div className="nav-views" aria-label={t("Smart folders")}>
      {shown[0]?.scope !== "starred" && vipItem}
      {shown.map((s) => {
        const id = `unified:${s.scope}`, n = counts?.[s.scope] ?? 0;
        const button = (
          <button key={s.scope} className={`nav-item${activeId === id ? " active" : ""}`} aria-current={activeId === id ? "page" : undefined} onClick={() => onOpen(id)}
            title={s.scope === "starred" ? t("Starred mail in every account") : t("Unread mail in every account (not Junk, Trash, Sent or Drafts)")}>
            <Icon name={s.icon} size={16} /><span className="nav-name">{t(s.name)}</span>{n > 0 && <span className="nav-count">{fmtNumber(n)}</span>}
          </button>
        );
        return s.scope === "starred" ? [button, vipItem] : button;
      })}
    </div>
  );
}
