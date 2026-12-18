import { useEffect, useState } from "react";
import { api, fmtSize } from "./api.ts";
import { Icon } from "./icons.tsx";
import { fmtNumber, t, tNode } from "./i18n.ts";
import { ncName, ncParam, useNc, type NcConn } from "./nc.ts";

interface Item { name: string; path: string; dir: boolean; size: number; type: string }

/**
 * Browse Nextcloud Files: choose files to attach, or choose a folder to save into. It opens on `conn` (the Nextcloud of the
 * mail account at hand; the main one when not given); with more than one Nextcloud connected, another can be chosen.
 */
export function NcFilePicker({ mode, title, conn, onPick, onClose }: { mode: "files" | "folder"; title: string; conn?: NcConn | null; onPick: (paths: string[], conn: NcConn | null) => void; onClose: () => void }) {
  const nc = useNc();
  const [cur, setCur] = useState<NcConn | null>(conn ?? nc.connections.find((c) => c.main) ?? null);
  const [path, setPath] = useState("/");
  const [items, setItems] = useState<Item[] | null>(null);
  const [err, setErr] = useState("");
  const [sel, setSel] = useState<Set<string>>(new Set());
  useEffect(() => {
    let live = true; setItems(null); setErr("");
    api<{ path: string; items: Item[] }>(`/nextcloud/files?path=${encodeURIComponent(path)}${ncParam(cur, "&")}`).then((r) => live && setItems(r.items)).catch((e) => live && setErr(e.message));
    return () => { live = false; };
  }, [path, cur?.id]);
  const switchTo = (id: string) => { setCur(nc.connections.find((c) => c.id === id) ?? null); setPath("/"); setSel(new Set()); };
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  const crumbs = path.split("/").filter(Boolean);
  return (
    <div className="modal-backdrop" style={{ zIndex: 120 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal md" role="dialog" aria-label={title} style={{ maxHeight: "min(640px, calc(100vh - 32px))" }}>
        <div className="modal-head">
          <b>{title}</b>
          {nc.connections.length > 1 && (
            <select className="nc-server" aria-label={t("Nextcloud")} value={cur?.id ?? ""} onChange={(e) => switchTo(e.target.value)}>
              {nc.connections.map((c) => <option key={c.id} value={c.id}>{ncName(c)}</option>)}
            </select>
          )}
          <span style={{ flex: 1 }} /><button className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="nc-crumbs">
          <button className="btn link" onClick={() => setPath("/")}><Icon name="cloud" size={14} /> {t("Files")}</button>
          {crumbs.map((c, i) => <span key={i}> / <button className="btn link" onClick={() => setPath("/" + crumbs.slice(0, i + 1).join("/"))}>{c}</button></span>)}
        </div>
        <div className="nc-list">
          {err && <div className="note error" style={{ margin: 12 }}>{err}</div>}
          {!items && !err && <p className="hint" style={{ padding: 16 }}>{t("Loading…")}</p>}
          {items && items.length === 0 && <p className="hint" style={{ padding: 16 }}>{t("This folder is empty.")}</p>}
          {items?.map((it) => (
            <div key={it.path} className={`nc-row${sel.has(it.path) ? " on" : ""}`}>
              {!it.dir && mode === "files" ? <input type="checkbox" aria-label={t("Select {name}", { name: it.name })} checked={sel.has(it.path)} onChange={() => setSel((s) => { const n = new Set(s); n.has(it.path) ? n.delete(it.path) : n.add(it.path); return n; })} /> : <span style={{ width: 16 }} />}
              <button className="nc-item" disabled={!it.dir && mode === "folder"} onClick={() => (it.dir ? setPath(it.path) : mode === "files" && setSel((s) => { const n = new Set(s); n.has(it.path) ? n.delete(it.path) : n.add(it.path); return n; }))}>
                <Icon name={it.dir ? "folder" : "file"} size={16} /><span className="nc-name">{it.name}</span>{!it.dir && <span className="hint">{fmtSize(it.size)}</span>}
              </button>
            </div>
          ))}
        </div>
        <div className="modal-foot">
          <span className="hint">{mode === "files" ? t("{count} selected", { count: fmtNumber(sel.size) }) : tNode("Save to {path}", { path: <b>{path}</b> })}</span>
          <div className="row">
            <button className="btn" onClick={onClose}>{t("Cancel")}</button>
            <button className="btn primary" disabled={mode === "files" && sel.size === 0} onClick={() => onPick(mode === "files" ? [...sel] : [path], cur)}>{mode === "files" ? t("Attach") : t("Save here")}</button>
          </div>
        </div>
      </div>
    </div>
  );
}
