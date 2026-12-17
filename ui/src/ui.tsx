import { createContext, useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { Icon, type IconName } from "./icons.tsx";
import { t } from "./i18n.ts";

// ------------------------------------------------------------------ toasts
export interface ToastInput { message: string; kind?: "info" | "error" | "success"; action?: { label: string; run: () => void }; ttl?: number }
interface Toast extends ToastInput { id: number }
const ToastCtx = createContext<(x: ToastInput) => number>(() => 0);
const DismissCtx = createContext<(id: number) => void>(() => {});
/** Show a message at the bottom of the screen, optionally with one action such as Undo. Returns its id. */
export const useToast = () => useContext(ToastCtx);
export const useDismissToast = () => useContext(DismissCtx);

/** How long a toast stays: longer for an error, longest when it offers an action (Undo) that needs time to reach. */
const ttlOf = (x: ToastInput) => x.ttl ?? (x.action ? 10000 : x.kind === "error" ? 8000 : 6000);

export function ToastProvider({ children }: { children: React.ReactNode }) {
  const [list, setList] = useState<Toast[]>([]);
  // while the pointer is over the toasts or the focus is in one, none of them goes away
  const [hover, setHover] = useState(false);
  const [focus, setFocus] = useState(false);
  const seq = useRef(0);
  const dismiss = useCallback((id: number) => setList((cur) => cur.filter((x) => x.id !== id)), []);
  const show = useCallback((x: ToastInput) => {
    const id = ++seq.current;
    setList((cur) => [...cur.slice(-3), { ...x, id }]);
    return id;
  }, []);
  // a removed toast takes its focus and the pointer with it, without a blur or mouseleave to say so
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!list.length) setHover(false);
    if (!box.current?.contains(document.activeElement)) setFocus(false);
  }, [list]);
  const paused = hover || focus;
  const item = (x: Toast) => <ToastItem key={x.id} x={x} paused={paused} dismiss={dismiss} />;
  return (
    <ToastCtx.Provider value={show}>
      <DismissCtx.Provider value={dismiss}>
        {children}
        <div className="toasts" ref={box} onMouseEnter={() => setHover(true)} onMouseLeave={() => setHover(false)}
          onFocus={() => setFocus(true)} onBlur={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setFocus(false); }}>
          {/* news is read out when the screen reader is free; errors at once */}
          <div role="status" aria-live="polite">{list.filter((x) => x.kind !== "error").map(item)}</div>
          <div role="alert">{list.filter((x) => x.kind === "error").map(item)}</div>
        </div>
      </DismissCtx.Provider>
    </ToastCtx.Provider>
  );
}

function ToastItem({ x, paused, dismiss }: { x: Toast; paused: boolean; dismiss: (id: number) => void }) {
  const left = useRef(ttlOf(x));
  useEffect(() => {
    if (paused) return;
    const start = Date.now();
    const timer = setTimeout(() => dismiss(x.id), left.current);
    return () => { clearTimeout(timer); left.current = Math.max(1500, left.current - (Date.now() - start)); };
  }, [paused, x.id, dismiss]);
  return (
    <div className={`toast ${x.kind ?? "info"}`}>
      <Icon name={x.kind === "error" ? "alert" : x.kind === "success" ? "check" : "info"} />
      <span className="toast-msg">{x.message}</span>
      {x.action && <button className="btn sm ghost toast-action" onClick={() => { x.action!.run(); dismiss(x.id); }}>{x.action.label}</button>}
      <button className="btn icon sm ghost" aria-label={t("Dismiss")} onClick={() => dismiss(x.id)}><Icon name="x" size={14} /></button>
    </div>
  );
}

// ------------------------------------------------------------------ dialogs
export interface ConfirmInput { title: string; message?: React.ReactNode; confirmLabel?: string; cancelLabel?: string; danger?: boolean }
/** `type: "password"` hides what is typed (a password asked for again, for example); "date" asks for a day (YYYY-MM-DD). */
export interface PromptInput { title: string; label: string; initial?: string; confirmLabel?: string; message?: React.ReactNode; type?: "text" | "password" | "date" }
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
  const ids = useId();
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
  // A question that removes or deletes something starts on Cancel, so Enter straight away does no harm.
  const danger = !!open && (open.kind === "confirm" ? !!open.danger : open.kind === "choose" && !!open.choices[0]?.danger);
  const several = open?.kind === "choose" && open.choices.length > 1;
  return (
    <DialogCtx.Provider value={value}>
      {children}
      {open && (
        <div className="modal-backdrop dialog-layer" onMouseDown={(e) => e.target === e.currentTarget && finish(false)}
          onKeyDown={(e) => { if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); finish(false); } }}>
          <form className={`modal dialog${several ? " wide" : ""}`} role={open.kind === "confirm" && open.danger ? "alertdialog" : "dialog"} aria-labelledby={`${ids}-title`} aria-describedby={open.message ? `${ids}-message` : undefined}
            onSubmit={(e) => { e.preventDefault(); finish(true); }}>
            <div className="modal-body">
              <h2 className="dialog-title" id={`${ids}-title`}>{open.title}</h2>
              {open.message && <div className="dialog-message" id={`${ids}-message`}>{open.message}</div>}
              {open.kind === "prompt" && (
                <label className="field">
                  <span className="field-label">{open.label}</span>
                  <input autoFocus type={open.type ?? "text"} autoComplete={open.type === "password" ? "off" : undefined} value={text} onChange={(e) => setText(e.target.value)} onFocus={(e) => e.target.select()} />
                </label>
              )}
            </div>
            <div className="modal-foot dialog-foot">
              <button type="button" className={`btn${several ? " dialog-cancel-apart" : ""}`} autoFocus={danger} onClick={() => finish(false)}>{open.kind !== "prompt" ? open.cancelLabel ?? t("Cancel") : t("Cancel")}</button>
              {open.kind === "choose" ? open.choices.map((c, i) => (
                <button key={c.value} type={i ? "button" : "submit"} className={`btn ${c.danger ? "danger danger-fill" : i ? "" : "primary"}`} autoFocus={!i && !danger} onClick={i ? () => finish(true, c.value) : undefined}>{c.label}</button>
              )).reverse() /* the main choice last, next to where the OK button sits */ : <button type="submit" className={`btn ${danger ? "danger danger-fill" : "primary"}`} autoFocus={open.kind === "confirm" && !danger}
                disabled={open.kind === "prompt" && !text.trim()}>
                {open.confirmLabel ?? t("OK")}
              </button>}
            </div>
          </form>
        </div>
      )}
    </DialogCtx.Provider>
  );
}

// ------------------------------------------------------------------ menus
export interface MenuItem { label: string; icon?: IconName; onClick?: () => void; checked?: boolean; danger?: boolean; hint?: string; /** secondary text such as a time ("Tue 08:00"), shown plain, not as a key */ detail?: string; disabled?: boolean; divider?: boolean; /** a submenu (right-click menus) */ children?: MenuItem[]; /** with `children`: a type-to-filter box */ filterable?: boolean;
  /** a section's heading inside a menu (not chosen; `label` is its text) */
  heading?: boolean;
  /** right-click menus: a row of icon buttons (each needs an icon; its label is the tooltip). `label` names the row for screen readers. */
  row?: MenuItem[] }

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
  const visible = needle ? items.filter((it) => !it.divider && !it.heading && it.label.toLowerCase().includes(needle)) : items;
  const pickable = visible.filter((it) => !it.divider && !it.disabled && !it.heading);
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  // closing from inside the list (Esc, a choice) puts the focus back on the button, not on the page
  const close = useCallback(() => {
    if (pop.current?.contains(document.activeElement)) trigger.current?.focus();
    setOpen(false);
  }, []);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => { if (!root.current?.contains(e.target as Node)) setOpen(false); };
    const esc = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); close(); } };
    document.addEventListener("mousedown", away); document.addEventListener("keydown", esc, true);
    return () => { document.removeEventListener("mousedown", away); document.removeEventListener("keydown", esc, true); };
  }, [open, close]);
  // opened, the focus goes into the list: its filter box, or its first entry
  useEffect(() => { if (open && !showFilter) menuItems(pop.current)[0]?.focus(); }, [open, showFilter]);
  const choose = (it: MenuItem) => { close(); it.onClick?.(); };
  return (
    <div className="menu" ref={root}>
      <button ref={trigger} className={`btn sm ${variant === "ghost" ? "ghost" : variant === "primary" ? "primary" : ""}${iconOnly ? " icon" : ""}`} aria-haspopup="menu" aria-expanded={open} aria-label={iconOnly ? (title ?? label) : undefined} title={title ?? label} disabled={disabled} onClick={() => setOpen(!open)}
        onKeyDown={(e) => { if (!open && (e.key === "ArrowDown" || e.key === "ArrowUp")) { e.preventDefault(); setOpen(true); } }}>
        {icon && <Icon name={icon} size={14} />}{!iconOnly && label && <span>{label}</span>}{!iconOnly && <Icon name="chevronDown" size={12} />}
      </button>
      {open && (
        <div ref={pop} className={`menu-pop ${align}`} role="menu" aria-label={label ?? title}
          onKeyDown={(e) => {
            if (e.target instanceof HTMLInputElement) return; // the filter box has its own keys
            if (e.key === "Tab") { setOpen(false); return; }
            if (moveFocus(e, pop.current)) e.stopPropagation();
          }}>
          {showFilter && (
            <input className="menu-filter" autoFocus placeholder={t("Type to filter…")} aria-label={t("Filter the list")} value={q}
              onChange={(e) => { setQ(e.target.value); setHi(0); }}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") { e.preventDefault(); setHi((h) => Math.min(pickable.length - 1, h + 1)); }
                else if (e.key === "ArrowUp") { e.preventDefault(); setHi((h) => Math.max(0, h - 1)); }
                else if (e.key === "Enter") { e.preventDefault(); const it = pickable[hi]; if (it) choose(it); }
                else if (e.key === "Tab") setOpen(false);
              }} />
          )}
          {needle && visible.length === 0 && <div className="hint" style={{ padding: "8px 10px" }}>{t("Nothing matches “{query}”", { query: q })}</div>}
          {visible.map((it, i) => it.divider ? <div key={i} className="menu-sep" role="separator" /> : it.heading ? <div key={i} className="menu-heading" role="presentation">{it.label}</div> : (
            <button key={i} {...itemRole(it)} tabIndex={-1} className={`menu-item${it.danger ? " danger" : ""}${showFilter && needle && pickable[hi] === it ? " hi" : ""}`} disabled={it.disabled} onClick={() => choose(it)}>
              <span className="menu-check">{it.checked && <Icon name="check" size={14} />}</span>
              {it.icon && <Icon name={it.icon} size={15} />}
              <span className="menu-label">{it.label}</span>
              {it.detail && <span className="menu-detail">{it.detail}</span>}
              {it.hint && <kbd>{it.hint}</kbd>}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

/** The role of a menu entry: one with a checked state (on or off) says so to screen readers. */
export const itemRole = (it: MenuItem) => it.checked === undefined
  ? { role: "menuitem" as const }
  : { role: "menuitemcheckbox" as const, "aria-checked": it.checked };

/** The entries of a menu that can be chosen, in order (not those of a submenu inside it). */
export const menuItems = (menu: HTMLElement | null) =>
  Array.from(menu?.querySelectorAll<HTMLButtonElement>(":scope > .menu-item:not(:disabled), :scope > .ctx-row > .menu-item:not(:disabled)") ?? []);

/** Arrow keys, Home and End move the focus through a menu's entries. True if the key was one of them. */
export function moveFocus(e: React.KeyboardEvent, menu: HTMLElement | null): boolean {
  const list = menuItems(menu);
  if (!list.length || !["ArrowDown", "ArrowUp", "Home", "End"].includes(e.key)) return false;
  e.preventDefault();
  const at = list.indexOf(document.activeElement as HTMLButtonElement);
  const next = e.key === "Home" ? 0 : e.key === "End" ? list.length - 1
    : at < 0 ? (e.key === "ArrowDown" ? 0 : list.length - 1)
    : (at + (e.key === "ArrowDown" ? 1 : -1) + list.length) % list.length;
  list[next]!.focus();
  return true;
}

/** Icon-only button with a tooltip (and the shortcut, if any). The icon is 14px, the size for small buttons. */
export function IconButton({ icon, label, hint, onClick, disabled, active, danger, size = 14, className = "" }: {
  icon: IconName; label: string; hint?: string; onClick?: () => void; disabled?: boolean; active?: boolean; danger?: boolean; size?: number; className?: string;
}) {
  return (
    <button type="button" className={`btn sm ghost icon${active ? " on" : ""}${danger ? " danger" : ""} ${className}`} title={hint ? `${label} (${hint})` : label} aria-label={label} disabled={disabled} onClick={onClick}>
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
export function isTyping(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el || !el.tagName) return false;
  if (el.tagName === "INPUT") return !/^(checkbox|radio|button|submit|reset|range|color|file|image)$/i.test((el as HTMLInputElement).type);
  return el.tagName === "TEXTAREA" || el.tagName === "SELECT" || el.isContentEditable;
}
