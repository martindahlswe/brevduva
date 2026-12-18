import { useEffect, useRef, useState } from "react";
import { t } from "./i18n.ts";

/**
 * A draggable divider between two columns (or, with axis "y", two rows). It resizes the element just before it (or, with
 * side "after", the one just after it: a panel on the right) by setting a CSS variable on <html> (so every rule using it
 * follows), and remembers the size. Double-click resets; arrow keys nudge it.
 */
export function Resizer({ cssVar, storageKey, min, max, label, axis = "x", side = "before" }: { cssVar: string; storageKey: string; min: number; max: number; label: string; axis?: "x" | "y"; side?: "before" | "after" }) {
  const y = axis === "y";
  const after = side === "after";
  const sized = () => (after ? ref.current?.nextElementSibling : ref.current?.previousElementSibling) as HTMLElement | null | undefined;
  const size = (el: Element) => (y ? el.getBoundingClientRect().height : el.getBoundingClientRect().width);
  const ref = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(min); // the width, for screen readers (a separator that can be moved needs a value)
  const set = (w: number) => {
    const v = Math.round(Math.min(max, Math.max(min, w)));
    document.documentElement.style.setProperty(cssVar, `${v}px`);
    setNow(v);
  };
  const measure = () => { const prev = sized(); if (prev) setNow(Math.round(Math.min(max, Math.max(min, size(prev))))); };
  useEffect(() => {
    const saved = Number(localStorage.getItem(storageKey));
    if (saved) set(saved); else measure();
  }, []);
  const save = () => { const v = parseInt(document.documentElement.style.getPropertyValue(cssVar)); if (v) localStorage.setItem(storageKey, String(v)); };
  return (
    <div ref={ref} className="resizer" role="separator" aria-orientation={y ? "horizontal" : "vertical"} aria-label={label} tabIndex={0}
      aria-valuemin={min} aria-valuemax={max} aria-valuenow={now} aria-valuetext={y ? t("{n} pixels high", { n: now }) : t("{n} pixels wide", { n: now })} title={t("Drag to resize, double-click to reset")}
      onPointerDown={(e) => {
        const prev = sized();
        if (!prev) return;
        e.preventDefault();
        ref.current!.setPointerCapture(e.pointerId);
        document.body.classList.add("resizing");
        const r = prev.getBoundingClientRect();
        const move = (ev: PointerEvent) => set(after ? (y ? r.bottom - ev.clientY : r.right - ev.clientX) : (y ? ev.clientY - r.top : ev.clientX - r.left));
        const up = () => { document.body.classList.remove("resizing"); ref.current?.removeEventListener("pointermove", move); ref.current?.removeEventListener("pointerup", up); save(); };
        ref.current!.addEventListener("pointermove", move); ref.current!.addEventListener("pointerup", up);
      }}
      onDoubleClick={() => { document.documentElement.style.removeProperty(cssVar); localStorage.removeItem(storageKey); requestAnimationFrame(measure); }}
      onKeyDown={(e) => {
        const [less, more] = y ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"];
        if (e.key !== less && e.key !== more) return;
        e.preventDefault();
        const prev = sized();
        if (!prev) return;
        // the divider moves the way the arrow points: for a panel after it, that makes the panel smaller
        set(size(prev) + ((e.key === more) !== after ? 16 : -16)); save();
      }} />
  );
}
