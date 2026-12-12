import { desktop } from "./embed.ts";
import { t } from "./i18n.ts";

/**
 * Nextcloud Talk conversations (which links count: talkLink.ts). In the desktop app they open in Hubbub or Nextcloud Talk when
 * installed (it asks when both are), otherwise in Talk on the web, as they always do in the browser.
 */
export { isTalkLink, talkLinkIn } from "./talkLink.ts";

type Toast = (x: { kind?: "info" | "error" | "success"; message: string; ttl?: number }) => void;
/** Opens a conversation link where the person wants it; says what happened when that is not obvious. */
export async function openTalk(url: string, toast: Toast, name?: string) {
  if (!desktop?.openTalk) { window.open(url, "_blank", "noopener,noreferrer"); return; }
  try {
    const r = await desktop.openTalk(url);
    if (r?.app === "talk" && r.copied) toast({ kind: "info", ttl: 12000, message: name
      ? t("Nextcloud Talk is starting. It cannot be opened at a conversation by other apps, so the link to “{name}” is copied: paste it into any chat there and click it, or search for the conversation.", { name })
      : t("Nextcloud Talk is starting. It cannot be opened at a conversation by other apps, so the link is copied: paste it into any chat there and click it, or search for the conversation.") });
  } catch (e: any) { toast({ kind: "error", message: e?.message ?? String(e) }); }
}
