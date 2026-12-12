import { useEffect, useState } from "react";
import { t } from "./i18n.ts";
import { Icon } from "./icons.tsx";
import { at, whenLabel } from "./schedule.tsx";

/** Pick a date and time in the future (snooze, send later). Loaded when first opened (see modals.tsx). */
export function PickTime({ title, onPick, onClose }: { title: string; onPick: (d: Date) => void; onClose: () => void }) {
  const local = (d: Date) => new Date(+d - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
  const [v, setV] = useState(local(at(new Date(+new Date() + 86400_000), 8)));
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  const d = new Date(v);
  const ok = !isNaN(+d) && +d > Date.now();
  return (
    <div className="modal-backdrop" style={{ zIndex: 130 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="modal sm" role="dialog" aria-label={title} onSubmit={(e) => { e.preventDefault(); if (ok) onPick(d); }}>
        <div className="modal-head"><b>{title}</b><span style={{ flex: 1 }} /><button type="button" className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body">
          <input type="datetime-local" aria-label={t("Date and time")} value={v} min={local(new Date())} onChange={(e) => setV(e.target.value)} autoFocus />
          <span className="hint">{ok ? whenLabel(d) : t("Choose a time in the future")}</span>
        </div>
        <div className="modal-foot"><span /><div className="row"><button type="button" className="btn" onClick={onClose}>{t("Cancel")}</button><button className="btn primary" disabled={!ok}>{t("Set")}</button></div></div>
      </form>
    </div>
  );
}
