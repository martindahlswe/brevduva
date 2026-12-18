import { useEffect, useId, useRef, useState } from "react";
import { IconButton } from "./ui.tsx";
import { t } from "./i18n.ts";
import { setTalkAsker, type TalkPick } from "./talk.ts";

/**
 * "Open this conversation in…": asked when both Hubbub and Nextcloud Talk are installed and no app is saved yet
 * (talk.ts). The answer can stick ("Always use this app"), changed again under Settings > Nextcloud. Mounted once per
 * window; nothing shows until a conversation is opened.
 */
export function TalkAppAsk() {
  const [open, setOpen] = useState(false);
  const [remember, setRemember] = useState(false);
  const done = useRef<((p: TalkPick | null) => void) | null>(null);
  const ids = useId();
  useEffect(() => {
    setTalkAsker(() => new Promise<TalkPick | null>((resolve) => {
      done.current?.(null); // one already open counts as cancelled
      done.current = resolve; setRemember(false); setOpen(true);
    }));
    return () => setTalkAsker(null);
  }, []);
  const finish = (app: TalkPick["app"] | null) => {
    const r = done.current; done.current = null; setOpen(false);
    r?.(app ? { app, remember } : null);
  };
  if (!open) return null;
  return (
    <div className="modal-backdrop dialog-layer" onMouseDown={(e) => e.target === e.currentTarget && finish(null)}
      onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); finish(null); } }}>
      <div className="modal sm" role="dialog" aria-labelledby={`${ids}-title`} aria-describedby={`${ids}-text`}>
        <div className="modal-head"><b id={`${ids}-title`}>{t("Open this conversation in…")}</b><span style={{ flex: 1 }} /><IconButton icon="x" label={t("Close")} hint="Esc" onClick={() => finish(null)} /></div>
        <div className="modal-body">
          <p className="hint" id={`${ids}-text`}>{t("Both Hubbub and Nextcloud Talk are on this computer. Nextcloud Talk cannot be opened at a conversation by other apps: it starts, and the conversation's link is copied.")}</p>
          <div className="talk-choice">
            <button type="button" className="btn primary" autoFocus onClick={() => finish("hubbub")}>Hubbub</button>
            <button type="button" className="btn" onClick={() => finish("talk")}>Nextcloud Talk</button>
            <button type="button" className="btn" onClick={() => finish("web")}>{t("Web browser")}</button>
          </div>
          <label className="check-row"><input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
            <span>{t("Always use this app")}<span className="field-hint">{t("Change it under Settings › Nextcloud.")}</span></span></label>
        </div>
        <div className="modal-foot"><span /><button type="button" className="btn" onClick={() => finish(null)}>{t("Cancel")}</button></div>
      </div>
    </div>
  );
}
