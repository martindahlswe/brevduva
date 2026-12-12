import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { openPicture, squarePhoto } from "./pictures.ts";
import { t } from "./i18n.ts";

/** The square the picture is cropped in, in CSS pixels. */
const VIEW = 288;
const MAX_ZOOM = 4;

/**
 * Crop a chosen picture to a square for a contact's photo: drag (or the arrow keys) to move it, the slider, the wheel or
 * + and - to zoom. The circle shows what round photos show. Gives a JPEG of at most 512 by 512 pixels as a data: URL.
 */
export function PhotoCrop({ file, onDone, onCancel }: { file: File; onDone: (photo: string) => void; onCancel: () => void }) {
  const ids = useId();
  const [pic, setPic] = useState<{ img: HTMLImageElement; url: string } | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  // zoom (1: the picture just covers the square) and where its top left corner is, in CSS pixels
  const [view, setView] = useState({ zoom: 1, x: 0, y: 0 });
  const drag = useRef<{ px: number; py: number; x: number; y: number } | null>(null);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let gone = false, url = "";
    openPicture(file).then((p) => {
      url = p.url;
      if (gone) { URL.revokeObjectURL(p.url); return; }
      const s = VIEW / Math.min(p.img.naturalWidth, p.img.naturalHeight);
      setPic(p); setView({ zoom: 1, x: (VIEW - p.img.naturalWidth * s) / 2, y: (VIEW - p.img.naturalHeight * s) / 2 });
      box.current?.focus();
    }).catch((e: Error) => setErr(e.message));
    return () => { gone = true; if (url) URL.revokeObjectURL(url); };
  }, [file]);

  const w = pic?.img.naturalWidth ?? 1, h = pic?.img.naturalHeight ?? 1;
  const base = VIEW / Math.min(w, h);
  const scale = base * view.zoom;
  /** Keeps the picture covering the square. */
  const fit = (v: { zoom: number; x: number; y: number }) => {
    const zoom = Math.min(MAX_ZOOM, Math.max(1, v.zoom)), s = base * zoom;
    return { zoom, x: Math.min(0, Math.max(VIEW - w * s, v.x)), y: Math.min(0, Math.max(VIEW - h * s, v.y)) };
  };
  /** Zoom, keeping the middle of the square where it is. */
  const zoomTo = (zoom: number) => setView((v) => {
    const cx = (VIEW / 2 - v.x) / (base * v.zoom), cy = (VIEW / 2 - v.y) / (base * v.zoom);
    const z = Math.min(MAX_ZOOM, Math.max(1, zoom));
    return fit({ zoom: z, x: VIEW / 2 - cx * base * z, y: VIEW / 2 - cy * base * z });
  });
  const move = (dx: number, dy: number) => setView((v) => fit({ ...v, x: v.x + dx, y: v.y + dy }));

  const use = async () => {
    if (!pic) return;
    setBusy(true); setErr("");
    try { onDone(await squarePhoto(pic.img, -view.x / scale, -view.y / scale, VIEW / scale)); }
    catch (e: any) { setErr(e.message); setBusy(false); }
  };

  return createPortal(
    // opened from inside the contact editor's form: React passes events up to it through the portal, so none go on
    <div className="modal-backdrop dialog-layer" onMouseDown={(e) => { e.stopPropagation(); if (e.target === e.currentTarget) onCancel(); }} onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => { e.stopPropagation(); if (e.key === "Escape") { e.preventDefault(); onCancel(); } }}>
      <form className="modal dialog con-crop" role="dialog" aria-labelledby={`${ids}-t`} onSubmit={(e) => { e.preventDefault(); e.stopPropagation(); void use(); }}>
        <div className="modal-body">
          <h2 className="dialog-title" id={`${ids}-t`}>{t("Crop the photo")}</h2>
          <div className="dialog-message hint">{t("Drag to move it; zoom with the slider. The circle is what round photos show.")}</div>
          <div ref={box} className="con-crop-box" tabIndex={0} role="img" aria-label={t("The picture, cropped to a square. Arrow keys move it, + and - zoom.")}
            style={{ width: VIEW, height: VIEW }}
            onPointerDown={(e) => { if (e.button !== 0) return; e.currentTarget.setPointerCapture(e.pointerId); drag.current = { px: e.clientX, py: e.clientY, x: view.x, y: view.y }; }}
            onPointerMove={(e) => { const d = drag.current; if (d) setView((v) => fit({ ...v, x: d.x + e.clientX - d.px, y: d.y + e.clientY - d.py })); }}
            onPointerUp={() => { drag.current = null; }} onPointerCancel={() => { drag.current = null; }}
            onWheel={(e) => zoomTo(view.zoom * (e.deltaY < 0 ? 1.1 : 1 / 1.1))}
            onKeyDown={(e) => {
              const step = e.shiftKey ? 40 : 10;
              const k: Record<string, () => void> = { ArrowLeft: () => move(step, 0), ArrowRight: () => move(-step, 0), ArrowUp: () => move(0, step), ArrowDown: () => move(0, -step), "+": () => zoomTo(view.zoom * 1.1), "=": () => zoomTo(view.zoom * 1.1), "-": () => zoomTo(view.zoom / 1.1) };
              if (k[e.key]) { e.preventDefault(); k[e.key]!(); }
            }}>
            {pic && <img src={pic.url} alt="" draggable={false} style={{ width: w, height: h, transform: `translate(${view.x}px, ${view.y}px) scale(${scale})` }} />}
            <span className="con-crop-ring" aria-hidden />
          </div>
          <label className="con-crop-zoom"><span className="hint">{t("Zoom")}</span>
            <input type="range" min={1} max={MAX_ZOOM} step={0.01} value={view.zoom} disabled={!pic} onChange={(e) => zoomTo(Number(e.target.value))} /></label>
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot dialog-foot">
          <button type="button" className="btn" onClick={onCancel}>{t("Cancel")}</button>
          <button type="submit" className="btn primary" disabled={!pic || busy}>{busy ? t("Making the photo…") : t("Use photo")}</button>
        </div>
      </form>
    </div>,
    document.body,
  );
}
