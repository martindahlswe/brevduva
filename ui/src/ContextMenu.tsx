import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { t } from "./i18n.ts";
import { Icon } from "./icons.tsx";
import { itemRole, useMedia, type MenuItem } from "./ui.tsx";

/**
 * Right-click menus. `useContextMenu()` returns a function: call it from onContextMenu with the event and the entries.
 * Entries can have `children` (a submenu; add `filterable` for long lists), a shortcut hint, and can be disabled or dangerous.
 * Works with the keyboard too: arrows to move, Right/Left for submenus, Enter to choose, Esc to close, and the menu key / Shift+F10 on a focused element.
 */
/** `filterable`: a long list gets a "Type to filter" box (a folder list opened with a key, for example). */
type Open = (e: { clientX: number; clientY: number; preventDefault: () => void; stopPropagation?: () => void }, items: MenuItem[], onClose?: () => void, opts?: { filterable?: boolean }) => void;
const Ctx = createContext<Open>(() => {});
export const useContextMenu = () => useContext(Ctx);

interface State { x: number; y: number; items: MenuItem[]; onClose?: () => void; filter?: boolean; /** counts the menus gone into on a phone: each is drawn anew */ depth?: number }

export function ContextMenuProvider({ children }: { children: React.ReactNode }) {
  const [s, setS] = useState<State | null>(null);
  const close = useCallback(() => setS((cur) => { cur?.onClose?.(); return null; }), []);
  const open = useCallback<Open>((e, items, onClose, opts) => {
    e.preventDefault(); e.stopPropagation?.();
    setS((cur) => { cur?.onClose?.(); return items.length ? { x: e.clientX, y: e.clientY, items, onClose, filter: !!opts?.filterable && items.length > 7 } : null; });
  }, []);

  // in a window as narrow as a phone there is no room for a submenu beside its menu (and a finger has no hover to open it
  // with): its choices take the menu's place
  const phone = useMedia("(max-width: 560px)");
  const into = useCallback((it: MenuItem) => setS((cur) => cur && { ...cur, items: it.children!, filter: !!it.filterable && it.children!.length > 7, depth: (cur.depth ?? 0) + 1 }), []);

  // Shift+F10 opens the focused element's menu (Macs have no menu key, and not every browser does this itself)
  useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key !== "F10" || !e.shiftKey || e.metaKey || e.ctrlKey || e.altKey) return;
      const el = document.activeElement;
      if (!(el instanceof HTMLElement) || el === document.body) return;
      e.preventDefault();
      const r = el.getBoundingClientRect();
      el.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: r.left + Math.min(24, r.width / 2), clientY: r.top + Math.min(r.height, 32) }));
    };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, []);

  useEffect(() => {
    if (!s) return;
    const away = (e: Event) => { if (!(e.target as Element).closest?.(".ctx")) close(); };
    // scrolling the page closes the menu, but scrolling inside the menu (a long submenu) must not
    const outside = (e: Event) => { const el = e.target; if (!(el instanceof Element) || !el.closest(".ctx")) close(); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); close(); } };
    document.addEventListener("mousedown", away, true); document.addEventListener("contextmenu", away, true);
    document.addEventListener("keydown", esc, true);
    window.addEventListener("resize", close); window.addEventListener("blur", close); document.addEventListener("scroll", outside, true); document.addEventListener("wheel", outside, { passive: true, capture: true });
    return () => {
      document.removeEventListener("mousedown", away, true); document.removeEventListener("contextmenu", away, true);
      document.removeEventListener("keydown", esc, true);
      window.removeEventListener("resize", close); window.removeEventListener("blur", close); document.removeEventListener("scroll", outside, true); document.removeEventListener("wheel", outside, true);
    };
  }, [s, close]);

  return (
    <Ctx.Provider value={open}>
      {children}
      {s && <div className="ctx" role="presentation"><Panel key={s.depth ?? 0} items={s.items} x={s.x} y={s.y} root close={close} filter={s.filter} into={phone ? into : undefined} /></div>}
    </Ctx.Provider>
  );
}

function Panel({ items, x, y, root, close, onLeft, filter, focusFirst, anchor, into }: { /** on a phone: shows a choice's own choices in place of this menu */ into?: (it: MenuItem) => void; items: MenuItem[]; x?: number; y?: number; root?: boolean; close: () => void; onLeft?: () => void; filter?: boolean;
  /** a submenu: the row it opens from (it is placed on the screen beside that row, not inside the menu around it, which
   * scrolls and so would cut off a submenu of a submenu) */ anchor?: HTMLElement | null;
  /** a submenu opened from the keyboard: the focus goes into it */ focusFirst?: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const rows = useRef<(HTMLDivElement | null)[]>([]);
  const [hi, setHi] = useState(-1);
  /** in a row of icons (`row`): the icon highlighted */
  const [col, setCol] = useState(0);
  const [child, setChild] = useState(-1);
  const [childFocus, setChildFocus] = useState(false);
  const openChild = (i: number, keyboard: boolean) => { if (into) return; setChild(i); setChildFocus(keyboard); };
  const [q, setQ] = useState("");
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);
  const [flip, setFlip] = useState(false);
  const needle = q.trim().toLowerCase();
  const shown = needle ? items.filter((i) => !i.divider && !i.heading && i.label.toLowerCase().includes(needle)) : items;
  const live = shown.map((it, i) => ({ it, i })).filter((r) => !r.it.divider && !r.it.disabled && !r.it.heading);

  // keep the panel on screen
  useLayoutEffect(() => {
    const el = ref.current; if (!el) return;
    const r = el.getBoundingClientRect(), W = window.innerWidth, H = window.innerHeight;
    if (root) { setPos({ left: Math.max(6, Math.min(x!, W - r.width - 6)), top: Math.max(6, Math.min(y!, H - r.height - 6)) }); return; }
    // a submenu: to the right of its row, or to the left where there is no room, and moved up to fit
    const a = anchor?.getBoundingClientRect(); if (!a) return;
    const right = a.right - 4, left = a.left - r.width + 4;
    const fits = right + r.width <= W - 6;
    setFlip(!fits);
    setPos({ left: fits || left < 6 ? Math.max(6, Math.min(right, W - r.width - 6)) : left, top: Math.max(6, Math.min(a.top - 5, H - r.height - 6)) });
  }, [root, x, y, items.length, q, anchor]);
  // once placed: a hidden panel cannot take the focus, and without it the keyboard could not use a menu opened from the keyboard
  const placed = !!pos;
  useEffect(() => { if (root && placed) (ref.current?.querySelector<HTMLElement>(".menu-filter") ?? ref.current)?.focus(); }, [root, placed]);
  // a submenu opened with the keyboard takes the focus: its filter box, or its first entry
  // (once placed: until then it is hidden, and a hidden element cannot take the focus)
  useEffect(() => {
    if (root || !focusFirst || !placed) return;
    const box = ref.current?.querySelector<HTMLElement>(":scope > .menu-filter");
    if (box) { box.focus(); return; }
    const first = shown.findIndex((it) => !it.divider && !it.disabled && !it.heading);
    if (first >= 0) { setHi(first); buttons.current[first]?.focus(); }
    else ref.current?.focus();
  }, [root, focusFirst, placed]); // eslint-disable-line react-hooks/exhaustive-deps
  // the entry reached with the keys or the pointer has the focus, so a screen reader reads it and the keys go on from
  // there; while typing in a filter box the focus stays in it
  useEffect(() => {
    const el = ref.current, a = document.activeElement;
    if (hi < 0 || !el || a instanceof HTMLInputElement) return;
    if (a && a !== document.body && !el.closest(".ctx")?.contains(a)) return;
    if (el.querySelector(".ctx-sub")?.contains(a)) return; // the focus is in a submenu of this one
    buttons.current[hi]?.focus();
  }, [hi, col]);
  // and on closing, the focus goes back to where it was, unless the chosen entry put it somewhere
  useEffect(() => {
    if (!root) return;
    const before = document.activeElement;
    return () => { if (before instanceof HTMLElement && before.isConnected && (!document.activeElement || document.activeElement === document.body)) before.focus(); };
  }, [root]);

  const choose = (it: MenuItem) => { if (it.disabled || it.divider) return; if (it.children) { into?.(it); return; } close(); it.onClick?.(); };
  const move = (d: number | "first" | "last") => {
    if (!live.length) return;
    // from the focused entry if there is one (a key can come before the highlight has been drawn)
    const focused = buttons.current.indexOf(document.activeElement as HTMLButtonElement);
    const at = live.findIndex((r) => r.i === (focused >= 0 ? focused : hi));
    const next = d === "first" ? 0 : d === "last" ? live.length - 1 : (at + d + live.length) % live.length;
    setHi(live[next]!.i); setChild(-1); setCol(0);
  };
  /** Left / Right in a row of icons: the next one, round and round. */
  const across = (d: number) => { const row = shown[hi]?.row?.filter((x) => !x.disabled); if (!row?.length) return; setCol((c) => (c + d + row.length) % row.length); };

  return (
    <div ref={ref} className={`ctx-panel${items.some((i) => i.checked) ? " has-check" : ""}${root ? "" : " ctx-sub"}${flip ? " flip" : ""}`} role="menu" tabIndex={-1}
      style={root ? { left: pos?.left ?? x, top: pos?.top ?? y, visibility: pos ? "visible" : "hidden" } : { left: pos?.left ?? 0, top: pos?.top ?? 0, visibility: pos ? "visible" : "hidden" }}
      onKeyDown={(e) => {
        const typing = e.target instanceof HTMLInputElement;
        if (typing && !["ArrowDown", "ArrowUp", "Enter", "ArrowLeft", "ArrowRight"].includes(e.key)) return;
        // a key this menu handles is not passed on to the menu around it (a submenu's keys are its own)
        const handled = () => { e.preventDefault(); e.stopPropagation(); };
        if (e.key === "ArrowDown") { handled(); move(1); }
        else if (e.key === "ArrowUp") { handled(); move(-1); }
        else if (e.key === "Home" && !typing) { handled(); move("first"); }
        else if (e.key === "End" && !typing) { handled(); move("last"); }
        else if ((e.key === "ArrowRight" || e.key === "ArrowLeft") && shown[hi]?.row) { handled(); across(e.key === "ArrowRight" ? 1 : -1); }
        else if (e.key === "ArrowRight" && shown[hi]?.children && !shown[hi]?.disabled) { handled(); openChild(hi, true); }
        else if (e.key === "ArrowLeft" && onLeft) { handled(); onLeft(); }
        else if (e.key === "Enter" || (e.key === " " && !typing)) {
          handled(); const it = (hi >= 0 ? shown[hi] : needle ? live[0]?.it : undefined); if (!it) return;
          if (it.row) { const r = it.row.filter((x) => !x.disabled)[col]; if (r) choose(r); return; }
          if (it.children && !into) openChild(shown.indexOf(it), true); else choose(it);
        }
      }}>
      {filter && <input className="menu-filter" autoFocus={!root} placeholder={t("Type to filter…")} aria-label={t("Filter the list")} value={q} onChange={(e) => { setQ(e.target.value); setHi(-1); }} />}
      {needle && shown.length === 0 && <div className="hint" style={{ padding: "8px 10px" }}>{t("Nothing matches “{query}”", { query: q })}</div>}
      {shown.map((it, i) => it.divider ? <div key={i} className="menu-sep" role="separator" /> : it.heading ? <div key={i} className="menu-heading" role="presentation">{it.label}</div> : it.row ? (
        <div key={i} className="ctx-iconrow" role="group" aria-label={it.label} onMouseEnter={() => { setHi(i); openChild(-1, false); }}>
          {it.row.filter((r) => !r.disabled).map((r, j) => (
            <button key={j} ref={(b) => { if (j === col) buttons.current[i] = b; }} role="menuitem" tabIndex={-1} aria-label={r.label}
              title={r.hint ? `${r.label} (${r.hint})` : r.label}
              className={`menu-item menu-icon${r.danger ? " danger" : ""}${hi === i && col === j ? " hi" : ""}`}
              onMouseEnter={() => setCol(j)} onClick={() => choose(r)}>
              {r.icon && <Icon name={r.icon} size={17} />}
            </button>
          ))}
        </div>
      ) : (
        <div key={i} ref={(d) => { rows.current[i] = d; }} className="ctx-row" onMouseEnter={() => { setHi(i); if (child !== i) openChild(it.children && !it.disabled ? i : -1, false); }}>
          <button ref={(b) => { buttons.current[i] = b; }} {...itemRole(it)} tabIndex={-1} aria-haspopup={it.children ? "menu" : undefined} aria-expanded={it.children ? child === i : undefined} disabled={it.disabled}
            className={`menu-item${it.danger ? " danger" : ""}${hi === i || child === i ? " hi" : ""}`}
            onClick={() => (it.children && !into ? openChild(i, false) : choose(it))}>
            <span className="menu-check">{it.checked && <Icon name="check" size={14} />}</span>
            {it.icon && <Icon name={it.icon} size={15} />}
            <span className="menu-label">{it.label}</span>
            {it.detail && <span className="menu-detail">{it.detail}</span>}
            {it.hint && <kbd>{it.hint}</kbd>}
            {it.children && <Icon name="chevronRight" size={13} />}
          </button>
          {it.children && child === i && <Panel items={it.children} anchor={rows.current[i]} filter={it.filterable && it.children.length > 7} close={close} focusFirst={childFocus}
            onLeft={() => { setChild(-1); (buttons.current[i] ?? ref.current)?.focus(); }} />}
        </div>
      ))}
    </div>
  );
}
