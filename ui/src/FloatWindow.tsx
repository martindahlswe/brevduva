import { createElement, useEffect, useRef, useState, type HTMLAttributes, type ReactNode } from "react";
import { t } from "./i18n.ts";

/**
 * A window inside the app that can be moved (by its header: `.modal-head` or `.preview-bar`, not from the buttons and fields
 * in it) and resized (from its edges and the grip in the bottom-right corner). Its size and place are kept per kind, so the
 * composer opens where it was left. It always stays inside the app, also when the app's window gets smaller.
 *
 * `modal`: a light backdrop, and the page behind cannot be used (the editors, the attachment viewer); keyboard focus is
 * handled by modalFocus.ts. Without it (the composer) the rest of the app stays usable, and the window starts at the
 * bottom right. Under 820px wide every one is a full-screen sheet, as before, and cannot be moved.
 *
 * The window itself (`as`, with role=dialog) fills a frame that carries the place, the size and the handles, so a dialog
 * that scrolls keeps its handles where they are.
 */
export interface Place { x: number; y: number; w: number; h: number }
const MIN_W = 360, MIN_H = 240, EDGE = 8;
const key = (kind: string) => `ncmail.win.${kind}`;
const NARROW = "(max-width: 820px)";

/** A place kept inside the app's window, no smaller than the minimum, and as large as the window at most. */
export function fit(p: Place, vw = window.innerWidth, vh = window.innerHeight): Place {
  const w = Math.round(Math.min(Math.max(p.w, MIN_W), vw - 2 * EDGE)), h = Math.round(Math.min(Math.max(p.h, MIN_H), vh - 2 * EDGE));
  const clamp = (v: number, lo: number, hi: number) => Math.round(Math.min(Math.max(v, lo), Math.max(lo, hi)));
  return { w, h, x: clamp(p.x, EDGE, vw - w - EDGE), y: clamp(p.y, EDGE, vh - h - EDGE) };
}
/** The kept place of a kind of window, if there is one. */
export function keptPlace(kind: string): Place | null {
  try {
    const p = JSON.parse(localStorage.getItem(key(kind)) ?? "null");
    return p && [p.x, p.y, p.w, p.h].every((n) => Number.isFinite(n)) ? p : null;
  } catch { return null; }
}
const keep = (kind: string, p: Place) => { try { localStorage.setItem(key(kind), JSON.stringify(p)); } catch { /* private mode: not kept */ } };

/** A key pressed in a window that leaves the app usable (the composer) is that window's, not the app's. */
export const inFloat = (t: EventTarget | null) => t instanceof Element && !!t.closest(".float-layer");

export function useNarrow() {
  const [narrow, setNarrow] = useState(() => window.matchMedia(NARROW).matches);
  useEffect(() => {
    const m = window.matchMedia(NARROW), h = () => setNarrow(m.matches);
    m.addEventListener("change", h);
    return () => m.removeEventListener("change", h);
  }, []);
  return narrow;
}

type Edge = "n" | "e" | "s" | "w" | "se";
const EDGES: Edge[] = ["n", "e", "s", "w", "se"];
/** Pressed here, the header moves the window; buttons, fields and menus in it keep working. */
const NOT_A_HANDLE = "button, a, input, select, textarea, label, [contenteditable], [role=menu], [role=group], .seg, .menu-pop";

export function FloatWindow({ kind, modal = true, width, label, as = "div", onBackdrop, layerClassName = "", children, className = "", ...props }: {
  /** whose size and place are kept: "compose", "event", "contact", "viewer" */
  kind: string; modal?: boolean;
  /** the width before it is resized, as CSS ("min(560px, 100%)") */
  width: string; label: string; as?: "div" | "form";
  /** a press on the backdrop (modal only) */
  onBackdrop?: () => void; layerClassName?: string; children: ReactNode;
} & Omit<HTMLAttributes<HTMLElement>, "children"> & { onSubmit?: (e: React.FormEvent<HTMLFormElement>) => void }) {
  const narrow = useNarrow();
  const [place, setPlace] = useState<Place | null>(() => { const p = keptPlace(kind); return p && fit(p); });
  const frame = useRef<HTMLDivElement>(null);
  const placed = !narrow && !!place;

  // the app's window got smaller (or larger): stay inside it
  useEffect(() => {
    if (!placed) return;
    const h = () => setPlace((p) => p && fit(p));
    window.addEventListener("resize", h);
    return () => window.removeEventListener("resize", h);
  }, [placed]);

  const drag = (e: React.PointerEvent, how: Edge | "move") => {
    if (narrow || e.button !== 0 || !frame.current) return;
    e.preventDefault();
    const b = frame.current.getBoundingClientRect();
    const from: Place = place ?? { x: b.left, y: b.top, w: b.width, h: b.height };
    const sx = e.clientX, sy = e.clientY;
    let now = from, done = false;
    // the pointer is the window's until it is let go, also outside the page (else the release can be missed, and the
    // window follows the pointer after it)
    const el = e.currentTarget as Element;
    try { el.setPointerCapture(e.pointerId); } catch { /* not every pointer can be captured */ }
    document.documentElement.classList.add("float-dragging"); // no text selection, and frames (a message, a PDF) do not take the pointer
    const move = (m: PointerEvent) => {
      const dx = m.clientX - sx, dy = m.clientY - sy;
      let { x, y, w, h } = from;
      if (how === "move") { x += dx; y += dy; } else {
        if (how === "e" || how === "se") w = Math.max(MIN_W, w + dx);
        if (how === "s" || how === "se") h = Math.max(MIN_H, h + dy);
        if (how === "w") { w = Math.max(MIN_W, from.w - dx); x = from.x + from.w - w; }
        if (how === "n") { h = Math.max(MIN_H, from.h - dy); y = from.y + from.h - h; }
      }
      now = fit({ x, y, w, h });
      setPlace(now);
    };
    const up = () => {
      if (done) return;
      done = true;
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      el.removeEventListener("lostpointercapture", up);
      document.documentElement.classList.remove("float-dragging");
      if (now !== from) keep(kind, now); // a press without a move keeps nothing (an unmoved window stays centred)
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    el.addEventListener("lostpointercapture", up);
  };

  const onPointerDown = (e: React.PointerEvent<HTMLElement>) => {
    props.onPointerDown?.(e);
    const t = e.target as Element;
    if (!t.closest(".modal-head, .preview-bar") || t.closest(NOT_A_HANDLE)) return;
    drag(e, "move");
  };

  const win = createElement(as, { ...props, role: "dialog", "aria-label": label, className, onPointerDown }, children);
  const box = (
    <div ref={frame} className={`float-frame${placed ? " placed" : ""}`}
      style={placed ? { left: place!.x, top: place!.y, width: place!.w, height: place!.h } : { ["--float-w" as any]: width }}>
      {win}
      {!narrow && EDGES.map((d) => <span key={d} className={`float-edge ${d}`} aria-hidden onPointerDown={(e) => drag(e, d)} />)}
      {!narrow && <span className="float-grip" aria-hidden title={t("Drag to resize")} onPointerDown={(e) => drag(e, "se")} />}
    </div>
  );
  return modal
    ? <div className={`modal-backdrop float-backdrop ${layerClassName}`} onMouseDown={(e) => { if (e.target === e.currentTarget) onBackdrop?.(); }}>{box}</div>
    : <div className={`float-layer ${layerClassName}`}>{box}</div>;
}
