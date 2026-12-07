import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { Icon, type IconName } from "./icons.tsx";

// ------------------------------------------------------------------ toasts
export interface ToastInput { message: string; kind?: "info" | "error" | "success"; action?: { label: string; run: () => void }; ttl?: number }
interface Toast extends ToastInput { id: number }
const ToastCtx = createContext<(t: ToastInput) => number>(() => 0);
const DismissCtx = createContext<(id: number) => void>(() => {});
/** Show a message at the bottom of the screen, optionally with one action such as Undo. Returns its id. */
export const useToast = () => useContext(ToastCtx);
export const useDismissToast = () => useContext(DismissCtx);

export function ToastProvider({ children }: { children: React.ReactNode }) {
  const [list, setList] = useState<Toast[]>([]);
  const seq = useRef(0);
  const dismiss = useCallback((id: number) => setList((cur) => cur.filter((t) => t.id !== id)), []);
  const show = useCallback((t: ToastInput) => {
    const id = ++seq.current;
    setList((cur) => [...cur.slice(-3), { ...t, id }]);
    setTimeout(() => dismiss(id), t.ttl ?? (t.kind === "error" ? 8000 : 6000));
    return id;
  }, [dismiss]);
  return (
    <ToastCtx.Provider value={show}>
      <DismissCtx.Provider value={dismiss}>
        {children}
        <div className="toasts" role="status" aria-live="polite">
          {list.map((t) => (
            <div key={t.id} className={`toast ${t.kind ?? "info"}`}>
              <Icon name={t.kind === "error" ? "alert" : t.kind === "success" ? "check" : "info"} />
              <span className="toast-msg">{t.message}</span>
              {t.action && <button className="btn sm ghost toast-action" onClick={() => { t.action!.run(); dismiss(t.id); }}>{t.action.label}</button>}
              <button className="btn icon sm ghost" aria-label="Dismiss" onClick={() => dismiss(t.id)}><Icon name="x" size={14} /></button>
            </div>
          ))}
        </div>
      </DismissCtx.Provider>
    </ToastCtx.Provider>
  );
}

// ------------------------------------------------------------------ dialogs
export interface ConfirmInput { title: string; message?: React.ReactNode; confirmLabel?: string; cancelLabel?: string; danger?: boolean }
export interface PromptInput { title: string; label: string; initial?: string; confirmLabel?: string; message?: React.ReactNode }
/** More than one way to go on: the first choice is the main button (Enter, shown last); Cancel or Esc gives null. */
export interface ChooseInput<T extends string = string> { title: string; message?: React.ReactNode; choices: { value: T; label: string; danger?: boolean }[]; cancelLabel?: string }
interface Dialogs { confirm: (o: ConfirmInput) => Promise<boolean>; prompt: (o: PromptInput) => Promise<string | null>; choose: <T extends string>(o: ChooseInput<T>) => Promise<T | null> }
type Open = ({ kind: "confirm" } & ConfirmInput) | ({ kind: "prompt" } & PromptInput) | ({ kind: "choose" } & ChooseInput);
const DialogCtx = createContext<Dialogs>({ confirm: async () => false, prompt: async () => null, choose: async () => null });
/** In-app replacements for window.confirm and window.prompt; each resolves when the person answers. */
export const useDialog = () => useContext(DialogCtx);

export function DialogProvider({ children }: { children: React.ReactNode }) {
  const [open, setOpen] = useState<Open | null>(null);
  const [text, setText] = useState("");
  const resolver = useRef<((v: any) => void) | null>(null);
  const ask = useCallback(<T,>(o: Open, init = ""): Promise<T> => new Promise<T>((resolve) => {
    resolver.current?.(o.kind === "confirm" ? false : null); // a dialog already open counts as cancelled
    resolver.current = resolve; setText(init); setOpen(o);
  }), []);
  const value = useRef<Dialogs>({
    confirm: (o) => ask<boolean>({ kind: "confirm", ...o }),
    prompt: (o) => ask<string | null>({ kind: "prompt", ...o }, o.initial ?? ""),
    choose: <T extends string>(o: ChooseInput<T>) => ask<T | null>({ kind: "choose", ...o }),
  }).current;
  const finish = (ok: boolean, choice?: string) => {
    const r = resolver.current; resolver.current = null;
    if (open?.kind === "prompt") r?.(ok ? text.trim() || null : null);
    else if (open?.kind === "choose") r?.(ok ? choice ?? open.choices[0]?.value ?? null : null);
    else r?.(ok);
    setOpen(null);
  };
  return (
    <DialogCtx.Provider value={value}>
      {children}
      {open && (
        <div className="modal-backdrop dialog-layer" onMouseDown={(e) => e.target === e.currentTarget && finish(false)}
          onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); finish(false); } }}>
          <form className="modal dialog" role={open.kind === "confirm" && open.danger ? "alertdialog" : "dialog"} aria-label={open.title}
            onSubmit={(e) => { e.preventDefault(); finish(true); }}>
            <div className="modal-body">
              <b className="dialog-title">{open.title}</b>
              {open.message && <div className="dialog-message">{open.message}</div>}
              {open.kind === "prompt" && (
                <label className="field">
                  <span className="field-label">{open.label}</span>
                  <input autoFocus value={text} onChange={(e) => setText(e.target.value)} onFocus={(e) => e.target.select()} />
                </label>
              )}
            </div>
            <div className="modal-foot dialog-foot">
              <button type="button" className="btn" onClick={() => finish(false)}>{open.kind !== "prompt" ? open.cancelLabel ?? "Cancel" : "Cancel"}</button>
              {open.kind === "choose" ? open.choices.map((c, i) => (
                <button key={c.value} type={i ? "button" : "submit"} className={`btn ${c.danger ? "danger" : i ? "" : "primary"}`} autoFocus={!i} onClick={i ? () => finish(true, c.value) : undefined}>{c.label}</button>
              )).reverse() /* the main choice last, next to where the OK button sits */ : <button type="submit" className={`btn ${open.kind === "confirm" && open.danger ? "danger" : "primary"}`} autoFocus={open.kind === "confirm"}
                disabled={open.kind === "prompt" && !text.trim()}>
                {open.confirmLabel ?? "OK"}
              </button>}
            </div>
          </form>
        </div>
      )}
    </DialogCtx.Provider>
  );
}

// ------------------------------------------------------------------ menus
export interface MenuItem { label: string; icon?: IconName; onClick?: () => void; checked?: boolean; danger?: boolean; hint?: string; disabled?: boolean; divider?: boolean; /** a submenu (right-click menus) */ children?: MenuItem[]; /** with `children`: a type-to-filter box */ filterable?: boolean }

/** A button that opens a small list of actions. Closes on outside click or Escape. */
export function Menu({ label, icon, items, align = "left", variant = "ghost", iconOnly, title, filterable, disabled }: {
  label?: string; icon?: IconName; items: MenuItem[]; align?: "left" | "right"; variant?: "ghost" | "default" | "primary"; iconOnly?: boolean; title?: string; disabled?: boolean;
  /** Show a type-to-filter box when the list is long (more than 7 entries). */
  filterable?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState("");
  const [hi, setHi] = useState(0);
  useEffect(() => { if (!open) { setQ(""); setHi(0); } }, [open]);
  const showFilter = !!filterable && items.length > 7;
  const needle = q.trim().toLowerCase();
  const visible = needle ? items.filter((it) => !it.divider && it.label.toLowerCase().includes(needle)) : items;
  const pickable = visible.filter((it) => !it.divider && !it.disabled);
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => { if (!root.current?.contains(e.target as Node)) setOpen(false); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); setOpen(false); } };
    document.addEventListener("mousedown", away); document.addEventListener("keydown", esc, true);
    return () => { document.removeEventListener("mousedown", away); document.removeEventListener("keydown", esc, true); };
  }, [open]);
  return (
    <div className="menu" ref={root}>
      <button className={`btn sm ${variant === "ghost" ? "ghost" : variant === "primary" ? "primary" : ""}${iconOnly ? " icon" : ""}`} aria-haspopup="menu" aria-expanded={open} title={title ?? label} disabled={disabled} onClick={() => setOpen(!open)}>
        {icon && <Icon name={icon} size={15} />}{!iconOnly && label && <span>{label}</span>}{!iconOnly && <Icon name="chevronDown" size={12} />}
      </button>
      {open && (
        <div className={`menu-pop ${align}`} role="menu">
          {showFilter && (
            <input className="menu-filter" autoFocus placeholder="Type to filter…" aria-label="Filter the list" value={q}
              onChange={(e) => { setQ(e.target.value); setHi(0); }}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") { e.preventDefault(); setHi((h) => Math.min(pickable.length - 1, h + 1)); }
                else if (e.key === "ArrowUp") { e.preventDefault(); setHi((h) => Math.max(0, h - 1)); }
                else if (e.key === "Enter") { e.preventDefault(); const it = pickable[hi]; if (it) { setOpen(false); it.onClick?.(); } }
              }} />
          )}
          {needle && visible.length === 0 && <div className="hint" style={{ padding: "8px 10px" }}>Nothing matches “{q}”</div>}
          {visible.map((it, i) => it.divider ? <div key={i} className="menu-sep" /> : (
            <button key={i} role="menuitem" className={`menu-item${it.danger ? " danger" : ""}${showFilter && needle && pickable[hi] === it ? " hi" : ""}`} disabled={it.disabled} onClick={() => { setOpen(false); it.onClick?.(); }}>
              <span className="menu-check">{it.checked && <Icon name="check" size={14} />}</span>
              {it.icon && <Icon name={it.icon} size={15} />}
              <span className="menu-label">{it.label}</span>
              {it.hint && <kbd>{it.hint}</kbd>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** Icon-only button with a tooltip (and the shortcut, if any). */
export function IconButton({ icon, label, hint, onClick, disabled, active, danger, size = 15, className = "" }: {
  icon: IconName; label: string; hint?: string; onClick?: () => void; disabled?: boolean; active?: boolean; danger?: boolean; size?: number; className?: string;
}) {
  return (
    <button className={`btn sm ghost icon${active ? " on" : ""}${danger ? " danger" : ""} ${className}`} title={hint ? `${label} (${hint})` : label} aria-label={label} disabled={disabled} onClick={onClick}>
      <Icon name={icon} size={size} filled={active && icon === "star"} />
    </button>
  );
}

/** An empty page or list: an icon, what goes here, and how to fill it. Small (inline) inside cards. */
export function EmptyState({ icon, title, text, action, small }: { icon: IconName; title: string; text?: React.ReactNode; action?: React.ReactNode; small?: boolean }) {
  return (
    <div className={`empty-state${small ? " small" : ""}`}>
      <span className="empty-icon" aria-hidden="true"><Icon name={icon} size={small ? 16 : 20} /></span>
      <div className="empty-title">{title}</div>
      {text && <div className="empty-text">{text}</div>}
      {action}
    </div>
  );
}

/** Something on its way: grey bars in the shape of what comes, named for screen readers. */
export function Skeleton({ label, lines = 3 }: { label: string; lines?: number }) {
  return (
    <div className="skeleton" role="status" aria-label={label}>
      {Array.from({ length: lines }, (_, i) => <span key={i} style={{ width: `${[92, 70, 82, 60][i % 4]}%` }} />)}
    </div>
  );
}

/** Whether a media query matches, now and as the window changes (e.g. "(max-width: 560px)" for phones). */
export function useMedia(query: string) {
  const [on, setOn] = useState(() => typeof window !== "undefined" && !!window.matchMedia?.(query).matches);
  useEffect(() => {
    const mq = window.matchMedia?.(query);
    if (!mq) return;
    const h = () => setOn(mq.matches);
    h(); mq.addEventListener("change", h);
    return () => mq.removeEventListener("change", h);
  }, [query]);
  return on;
}

/** True while keys go into a text field (an input you type in, a textarea, a select or the editor), where single-key shortcuts must not act. A checkbox or a button is not one. */
export function isTyping(t: EventTarget | null): boolean {
  const el = t as HTMLElement | null;
  if (!el || !el.tagName) return false;
  if (el.tagName === "INPUT") return !/^(checkbox|radio|button|submit|reset|range|color|file|image)$/i.test((el as HTMLInputElement).type);
  return el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable;
}
