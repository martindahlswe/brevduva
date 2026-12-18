import { api } from "./api.ts";
import { desktop } from "./embed.ts";
import { ncField, type NcConn } from "./nc.ts";
import { t } from "./i18n.ts";

/**
 * Nextcloud Talk conversations (which links count: talkLink.ts). In the desktop app they open in Hubbub or Nextcloud Talk when
 * installed (it asks when both are: TalkAppAsk.tsx), otherwise in Talk on the web, as they always do in the browser.
 */
export { isTalkLink, talkLinkIn } from "./talkLink.ts";

export type TalkApp = "hubbub" | "talk" | "web";
/** What the person picked when asked, and whether it sticks. */
export interface TalkPick { app: TalkApp; remember: boolean }

/** Asks which app (set by TalkAppAsk while it is mounted); null: nobody to ask, so the conversation opens on the web. */
let asker: (() => Promise<TalkPick | null>) | null = null;
export const setTalkAsker = (f: typeof asker) => { asker = f; };

type Toast = (x: { kind?: "info" | "error" | "success"; message: string; ttl?: number; action?: { label: string; run: () => void } }) => void;
/** Opens a conversation link where the person wants it; says what happened when that is not obvious. */
export async function openTalk(url: string, toast: Toast, name?: string) {
  if (!desktop?.openTalk) { window.open(url, "_blank", "noopener,noreferrer"); return; }
  try {
    let r = await desktop.openTalk(url);
    if (r?.ask) {
      const pick = asker ? await asker() : { app: "web" as const, remember: false };
      if (!pick) return;
      r = await desktop.openTalk(url, pick);
    }
    if (r?.app !== "talk") return;
    if (r.copied) toast({ kind: "info", ttl: 12000, message: name
      ? t("Nextcloud Talk is starting. It cannot be opened at a conversation by other apps, so the link to “{name}” is copied: paste it into any chat there and click it, or search for the conversation.", { name })
      : t("Nextcloud Talk is starting. It cannot be opened at a conversation by other apps, so the link is copied: paste it into any chat there and click it, or search for the conversation.") });
    else toast({ kind: "info", ttl: 20000, message: t("Nextcloud Talk is starting. It cannot be opened at a conversation by other apps: copy the link, paste it into any chat there and click it, or search for the conversation."),
      action: { label: t("Copy link"), run: () => { navigator.clipboard.writeText(url).catch(() => {}); } } });
  } catch (e: any) { toast({ kind: "error", message: e?.message ?? String(e) }); }
}

/** Opens the Talk conversation with the person at `email` (started if there is none), as Join meeting opens one. */
export async function messageInTalk(email: string, conn: NcConn | null, toast: Toast) {
  try {
    const r = await api<{ url: string; name: string }>("/nextcloud/talk/direct", { method: "POST", body: JSON.stringify({ email, ...ncField(conn) }) });
    await openTalk(r.url, toast, r.name);
  } catch (err: any) { toast({ kind: "error", message: err.message }); }
}
