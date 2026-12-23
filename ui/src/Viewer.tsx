/** Dialogs that look at a message's source or an attachment. Loaded when first opened (see modals.tsx). */
import { useEffect, useState } from "react";
import { api, fmtSize } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useToast } from "./ui.tsx";
import { FloatWindow } from "./FloatWindow.tsx";
import { t } from "./i18n.ts";

function useEscape(onClose: () => void) {
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
}

/** The raw message: every header, and the source. */
export function SourceModal({ messageId, onClose }: { messageId: string; onClose: () => void }) {
  const toast = useToast();
  const [d, setD] = useState<{ headers: { name: string; value: string }[]; source: string; truncated: boolean; size: number } | null>(null);
  const [tab, setTab] = useState<"headers" | "source">("headers");
  const [err, setErr] = useState("");
  useEscape(onClose);
  useEffect(() => { api<any>(`/messages/${messageId}/source`).then(setD).catch((e) => setErr(e.message)); }, [messageId]);
  return (
    <div className="modal-backdrop" style={{ zIndex: 120 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal lg" role="dialog" aria-label={t("Message source")} style={{ height: "min(700px, calc(100vh - 32px))" }}>
        <div className="modal-head">
          <b>{t("Message source")}</b>
          <div className="seg" style={{ marginLeft: 12 }}><button className={tab === "headers" ? "on" : ""} onClick={() => setTab("headers")}>{t("Headers")}</button><button className={tab === "source" ? "on" : ""} onClick={() => setTab("source")}>{t("Full source")}</button></div>
          <span style={{ flex: 1 }} />
          {d && <button className="btn sm" onClick={() => { navigator.clipboard.writeText(tab === "headers" ? d.headers.map((h) => `${h.name}: ${h.value}`).join("\n") : d.source); toast({ message: t("Copied") }); }}><Icon name="copy" size={14} /> {t("Copy")}</button>}
          <a className="btn sm" href={`/api/messages/${messageId}/source?download=1`}><Icon name="download" size={14} /> {t("Download .eml")}</a>
          <button className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button>
        </div>
        <div style={{ flex: 1, overflow: "auto", padding: 16 }}>
          {err && <div className="note error">{err}</div>}
          {!d && !err && <p className="hint">{t("Loading…")}</p>}
          {d && tab === "headers" && (
            <table className="hdr-table"><tbody>{d.headers.map((h, i) => <tr key={i}><th>{h.name}</th><td>{h.value}</td></tr>)}</tbody></table>
          )}
          {d && tab === "source" && <><pre className="source">{d.source}</pre>{d.truncated && <p className="hint">{t("Only the first 2 MB are shown ({size} in total). Download the .eml for everything.", { size: fmtSize(d.size) })}</p>}</>}
        </div>
      </div>
    </div>
  );
}

export interface Att { idx: number; filename: string; contentType: string; size: number }

/** Look at an attachment without downloading it; arrows move between the previewable ones. */
export function AttachmentPreview({ messageId, items, start, onClose, extra }: { messageId: string; items: Att[]; start: number; onClose: () => void; extra?: (a: Att) => React.ReactNode }) {
  const [i, setI] = useState(start);
  useEscape(onClose);
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "ArrowRight") setI((x) => Math.min(items.length - 1, x + 1)); if (e.key === "ArrowLeft") setI((x) => Math.max(0, x - 1)); };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [items.length]);
  const a = items[i]!;
  const url = `/api/messages/${messageId}/attachments/${a.idx}`;
  const type = a.contentType.split(";")[0]!.toLowerCase();
  return (
    <FloatWindow kind="viewer" width="min(1100px, 100%)" onBackdrop={onClose} layerClassName="float-over" className="preview" label={t("Preview {name}", { name: a.filename })}>
        <div className="preview-bar">
          <b className="att-name" style={{ flex: 1 }}><bdi dir="ltr">{a.filename}</bdi></b><span className="hint">{fmtSize(a.size)}{items.length > 1 ? " · " + t("{n} of {total}", { n: i + 1, total: items.length }) : ""}</span>
          {items.length > 1 && <><button className="btn icon sm ghost" aria-label={t("Previous")} disabled={i === 0} onClick={() => setI(i - 1)}><Icon name="chevronLeft" /></button><button className="btn icon sm ghost" aria-label={t("Next")} disabled={i === items.length - 1} onClick={() => setI(i + 1)}><Icon name="chevronRight" /></button></>}
          {extra?.(a)}
          <a className="btn sm" href={url}><Icon name="download" size={14} /> {t("Download")}</a>
          <button className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button>
        </div>
        <div className="preview-body">
          {type.startsWith("image/") ? <img key={url} src={`${url}?inline=1`} alt={a.filename} />
            : type.startsWith("video/") ? <video key={url} src={`${url}?inline=1`} controls />
            : type.startsWith("audio/") ? <audio key={url} src={`${url}?inline=1`} controls />
            : <iframe key={url} src={`${url}?inline=1`} title={a.filename} />}
        </div>
    </FloatWindow>
  );
}
