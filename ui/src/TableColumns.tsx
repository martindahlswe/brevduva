import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { t } from "./i18n.ts";
import { Icon } from "./icons.tsx";
import { COLS, DEFAULT_COLS, KEY_STEP, MAX_WIDTH, colWidth, moveCol, moveColTo, resetWidth, setWidth, shownCols, stringifyCols, tableTemplate, toggleCol, type ColId, type TableCols } from "./listColumns.ts";

/** The Table layout's heading row: a sortable heading per column, with a handle on its right edge to drag its width. */
export function TableHead({ cols, onCols, head, onMenu }: {
  cols: TableCols; onCols: (c: TableCols) => void;
  /** A column's heading: a sort button, or plain text for a column that does not sort. */
  head: (id: ColId) => React.ReactNode;
  /** Right-click (or Shift+F10): the Columns menu, at that point. */
  onMenu: (x: number, y: number) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  /** While dragging: the list pane's grid template follows the pointer (rows are not redrawn); the pref is saved on release. */
  const live = (c: TableCols) => (ref.current?.closest(".list-pane") as HTMLElement | null)?.style.setProperty("--tcols", tableTemplate(c));
  return (
    <div ref={ref} className="table-head" role="group" aria-label={t("Columns")} onContextMenu={(e) => { e.preventDefault(); onMenu(e.clientX, e.clientY); }}>
      <span />
      {shownCols(cols).map((id) => {
        const def = COLS[id];
        const resizable = def.width != null && !def.fixed;
        const w = colWidth(cols, id);
        return (
          <div key={id} className={`th-cell tc-${id}`}>
            {head(id)}
            {resizable && (
              <div className="col-handle" role="separator" aria-orientation="vertical" tabIndex={0} aria-label={t("Width of {column}", { column: t(def.label) })}
                aria-valuemin={def.min} aria-valuemax={MAX_WIDTH} aria-valuenow={w} aria-valuetext={t("{n} pixels wide", { n: w })} title={t("Drag to resize, double-click to reset")}
                onPointerDown={(e) => {
                  if (e.button !== 0) return;
                  e.preventDefault();
                  const el = e.currentTarget;
                  el.setPointerCapture(e.pointerId);
                  document.body.classList.add("resizing");
                  const x0 = e.clientX;
                  let last = cols;
                  const move = (ev: PointerEvent) => { last = setWidth(cols, id, w + ev.clientX - x0); live(last); };
                  const up = () => {
                    document.body.classList.remove("resizing");
                    el.removeEventListener("pointermove", move); el.removeEventListener("pointerup", up); el.removeEventListener("pointercancel", up);
                    if (last !== cols) onCols(last);
                  };
                  el.addEventListener("pointermove", move); el.addEventListener("pointerup", up); el.addEventListener("pointercancel", up);
                }}
                onDoubleClick={() => onCols(resetWidth(cols, id))}
                onKeyDown={(e) => {
                  const step = e.key === "ArrowLeft" ? -KEY_STEP : e.key === "ArrowRight" ? KEY_STEP : 0;
                  if (e.key === "Home" || e.key === "End") { e.preventDefault(); onCols(setWidth(cols, id, e.key === "Home" ? def.min : MAX_WIDTH)); return; }
                  if (!step) return;
                  e.preventDefault();
                  onCols(setWidth(cols, id, w + step));
                }} />
            )}
          </div>
        );
      })}
    </div>
  );
}

/**
 * The Columns menu: a checkbox per column, in their order (top is leftmost). Reorder by dragging a row, with the
 * Move up / Move down buttons, or Alt+Up / Alt+Down on a row. Esc or a click elsewhere closes it.
 */
export function ColumnsMenu({ x, y, cols, onCols, onClose }: { x: number; y: number; cols: TableCols; onCols: (c: TableCols) => void; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });
  const [drag, setDrag] = useState<ColId | null>(null);
  const [over, setOver] = useState<{ id: ColId; where: "before" | "after" } | null>(null);
  const back = useRef<Element | null>(document.activeElement);
  // kept on the screen
  useLayoutEffect(() => {
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    setPos({ left: Math.max(8, Math.min(x, window.innerWidth - r.width - 8)), top: Math.max(8, Math.min(y, window.innerHeight - r.height - 8)) });
  }, [x, y]);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>("input")?.focus();
    const away = (e: MouseEvent) => { if (!ref.current?.contains(e.target as Node)) onClose(); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    document.addEventListener("mousedown", away, true); document.addEventListener("keydown", esc, true);
    const backTo = back.current;
    return () => {
      document.removeEventListener("mousedown", away, true); document.removeEventListener("keydown", esc, true);
      if (backTo instanceof HTMLElement && ref.current?.contains(document.activeElement)) backTo.focus();
    };
  }, []);
  const isDefault = stringifyCols(cols) === stringifyCols(DEFAULT_COLS);
  /** Keeps the focus on the same row's control after it moved. */
  const refocus = (id: ColId, sel: string) => requestAnimationFrame(() => ref.current?.querySelector<HTMLElement>(`[data-col="${id}"] ${sel}`)?.focus());
  /** Dragging a row by its grip (pointer events, not HTML drag and drop, which the app's window may keep for files). */
  const grab = (e: React.PointerEvent, id: ColId) => {
    if (e.button !== 0) return;
    e.preventDefault();
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    setDrag(id);
    let target: { id: ColId; where: "before" | "after" } | null = null;
    const move = (ev: PointerEvent) => {
      const row = Array.from(ref.current?.querySelectorAll<HTMLElement>(".cols-row") ?? []).find((r) => { const b = r.getBoundingClientRect(); return ev.clientY >= b.top && ev.clientY < b.bottom; });
      const b = row?.getBoundingClientRect();
      target = row && b ? { id: row.dataset.col as ColId, where: ev.clientY < b.top + b.height / 2 ? "before" : "after" } : null;
      setOver(target);
    };
    const up = () => {
      el.removeEventListener("pointermove", move); el.removeEventListener("pointerup", up); el.removeEventListener("pointercancel", up);
      if (target && target.id !== id) onCols(moveColTo(cols, id, target.id, target.where));
      setDrag(null); setOver(null);
    };
    el.addEventListener("pointermove", move); el.addEventListener("pointerup", up); el.addEventListener("pointercancel", up);
  };
  const moveBy = (id: ColId, by: -1 | 1, sel: string) => { onCols(moveCol(cols, id, by)); refocus(id, sel); };
  return (
    <div ref={ref} className="cols-menu" role="dialog" aria-label={t("Columns")} style={{ left: pos.left, top: pos.top }} onContextMenu={(e) => e.preventDefault()}>
      <div className="cols-title">{t("Columns")}</div>
      <div className="hint cols-hint">{t("Drag to reorder. The top one is on the left.")}</div>
      <ul className="cols-list">
        {cols.order.map((id, i) => {
          const on = !cols.hidden.includes(id);
          const line = over?.id === id && drag && drag !== id ? ` drop-${over.where}` : "";
          return (
            <li key={id} data-col={id} className={`cols-row${drag === id ? " dragging" : ""}${line}`}
              onKeyDown={(e) => {
                if (!e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
                e.preventDefault();
                moveBy(id, e.key === "ArrowUp" ? -1 : 1, "input");
              }}>
              <span className="cols-grip" aria-hidden="true" title={t("Drag to reorder")} onPointerDown={(e) => grab(e, id)}>⋮⋮</span>
              <label className="cols-check">
                <input type="checkbox" checked={on} disabled={id === "subject"} onChange={() => onCols(toggleCol(cols, id))} aria-describedby={id === "subject" ? "cols-subject-hint" : undefined} />
                <span>{t(COLS[id].label)}</span>
                {id === "attach" && <Icon name="paperclip" size={12} />}
                {id === "subject" && <span id="cols-subject-hint" className="hint">{t("Always shown")}</span>}
              </label>
              <button type="button" className="btn sm ghost icon cols-up" aria-label={t("Move {column} up", { column: t(COLS[id].label) })} title={t("Move up (Alt+Up)")} disabled={i === 0} onClick={() => moveBy(id, -1, ".cols-up")}><Icon name="arrowUp" size={12} /></button>
              <button type="button" className="btn sm ghost icon cols-down" aria-label={t("Move {column} down", { column: t(COLS[id].label) })} title={t("Move down (Alt+Down)")} disabled={i === cols.order.length - 1} onClick={() => moveBy(id, 1, ".cols-down")}><Icon name="arrowDown" size={12} /></button>
            </li>
          );
        })}
      </ul>
      <div className="cols-foot">
        <button type="button" className="btn sm" disabled={isDefault} onClick={() => onCols(structuredClone(DEFAULT_COLS))}>{t("Reset columns")}</button>
      </div>
    </div>
  );
}
