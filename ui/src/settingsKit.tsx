import { Icon } from "./icons.tsx";
import { cloneElement, isValidElement, useCallback, useEffect, useId, useRef, useState } from "react";
import { Skeleton, useDialog, useDismissToast, useToast } from "./ui.tsx";
import { usePref } from "./prefs.ts";
import type { Prefs } from "./prefs.ts";
import { N_, intlLocale, t } from "./i18n.ts";

/**
 * What every settings page shares, so they behave alike:
 *  - Field: label, control, then the hint below it; "(optional)" after the label of a field that may stay empty.
 *  - Forms with several fields keep their edits until Save in a SaveBar ("You have unsaved changes", Discard, Save), and
 *    say so with useUnsaved, so leaving Settings or the page asks first (confirmDiscard).
 *  - A single control (a checkbox, a select, a colour) saves at once, with one quiet "Saved" (useSaved).
 *  - useRun: errors become a note in the card, success a toast; nothing is swallowed.
 */

export function Field({ label, hint, optional, group, className, children }: {
  label: React.ReactNode; hint?: React.ReactNode; optional?: boolean;
  /** the control is not one input (buttons, radios): a group named by the label instead of a <label> */
  group?: boolean; className?: string; children: React.ReactNode;
}) {
  const id = useId();
  const cls = `field${className ? ` ${className}` : ""}`;
  const name = <>{label}{optional && <span className="field-optional"> {t("(optional)")}</span>}</>;
  const tail = hint && <span className="field-hint" id={`${id}-h`}>{hint}</span>;
  if (group) return <div className={cls} role="group" aria-labelledby={`${id}-l`}><span className="field-label" id={`${id}-l`}>{name}</span>{children}{tail}</div>;
  // one control: the label names it and the hint describes it (the hint is not part of its name)
  if (isValidElement<Record<string, unknown>>(children)) {
    const own = children.props.id as string | undefined;
    const control = cloneElement(children, { id: own ?? `${id}-c`, "aria-describedby": hint ? `${id}-h` : undefined });
    return <div className={cls}><label className="field-label" htmlFor={own ?? `${id}-c`}>{name}</label>{control}{tail}</div>;
  }
  return <label className={cls}><span className="field-label">{name}</span>{children}{tail}</label>;
}

/**
 * What a card that asks the server shows until it has an answer: a placeholder while it loads, or what went wrong and
 * Try again. `load` asks (and keeps the answer itself); `view(label)` is the placeholder or the error, null once loaded.
 * The rest of the page, and the app's own settings, stay usable meanwhile.
 */
export function useLoad(load: () => Promise<unknown>, deps: React.DependencyList) {
  const [loading, setLoading] = useState(true), [error, setError] = useState("");
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const retry = useCallback(() => {
    let live = true;
    setError(""); setLoading(true);
    load().then(() => { if (live) setLoading(false); }, (e: any) => { if (live) { setError(e?.message ?? String(e)); setLoading(false); } });
    return () => { live = false; };
  }, deps);
  useEffect(retry, [retry]);
  const view = (label: string) => error ? (
    <div className="note error" role="alert">
      {t("Couldn't load this: {error}", { error })}{" "}
      <button type="button" className="btn sm" onClick={() => retry()}>{t("Try again")}</button>
    </div>
  ) : loading ? <Skeleton label={label} lines={2} /> : null;
  return { loading, error, retry, view };
}

/**
 * A card for settings few people need (Advanced): its title and one line on what it is, its settings folded away until
 * opened. `open` opens it from the start, for one whose settings aren't the usual ones (so they are seen).
 */
export function FoldCard({ title, about, open, children }: { title: string; about: string; open?: boolean; children: React.ReactNode }) {
  return (
    <details className="card fold-card" open={open || undefined}>
      <summary>
        <Icon name="chevronRight" size={14} />
        <span className="fold-card-head"><span className="fold-card-title">{title}</span><span className="hint">{about}</span></span>
        <span className="chip">{t("Advanced")}</span>
      </summary>
      <div className="fold-card-body">{children}</div>
    </details>
  );
}

/** The connection security choices, in one order and wording wherever a server is entered. */
export const SECURITY_OPTIONS: ["tls" | "starttls" | "none", string][] = [["tls", "SSL/TLS"], ["starttls", "STARTTLS"], ["none", N_("None (not recommended)")]]; // shown with t()

// ------------------------------------------------------------------ unsaved edits
interface Unsaved { what: string; message: string }
const unsaved = new Map<object, Unsaved>();

/** A form says it has unsaved edits: `what` names them in the question ("“Invoices”", "the account details"), translated. */
export function useUnsaved(dirty: boolean, what: string, message = t("You changed it but haven't saved it.")) {
  const key = useRef({}).current;
  useEffect(() => {
    if (dirty) unsaved.set(key, { what, message }); else unsaved.delete(key);
  }, [key, dirty, what, message]);
  useEffect(() => () => { unsaved.delete(key); }, [key]);
}

/** Before leaving Settings or a page: true when nothing is unsaved, or the person chose to discard it. */
export async function confirmDiscard(dialog: ReturnType<typeof useDialog>): Promise<boolean> {
  if (!unsaved.size) return true;
  const list = [...unsaved.values()];
  const one = list.length === 1 ? list[0]! : null;
  const ok = await dialog.confirm({
    title: one ? t("Discard your changes to {what}?", { what: one.what }) : t("Discard your changes?"),
    message: one ? one.message : t("You changed {what} but haven't saved them.", { what: new Intl.ListFormat(intlLocale(), { type: "conjunction" }).format(list.map((u) => u.what)) }),
    cancelLabel: t("Keep editing"), confirmLabel: t("Discard"), danger: true,
  });
  if (ok) unsaved.clear(); // the forms go with the page
  return ok;
}

/** The bar under a form with unsaved edits. Sticks to the bottom of the settings page while it scrolls. */
export function SaveBar({ busy, canSave = true, text = t("You have unsaved changes"), saveLabel = t("Save"), onDiscard, onSave, children }: {
  busy?: boolean; canSave?: boolean; text?: string; saveLabel?: string; onDiscard: () => void; onSave: () => void;
  /** more buttons, before Discard (e.g. Test connection) */
  children?: React.ReactNode;
}) {
  return (
    <div className="save-bar" role="group" aria-label={t("Unsaved changes")}>
      <span className="save-bar-text">{text}</span>
      {children}
      <button type="button" className="btn" disabled={busy} onClick={onDiscard}>{t("Discard")}</button>
      <button type="button" className="btn primary" disabled={busy || !canSave} onClick={onSave}>{busy ? t("Saving…") : saveLabel}</button>
    </div>
  );
}

// ------------------------------------------------------------------ feedback
let lastSaved = 0;
/** The one quiet confirmation: a short success toast that replaces the one before it (so quick changes show one). */
export function useSaved() {
  const toast = useToast(), dismiss = useDismissToast();
  return useCallback((message = t("Saved")) => {
    if (lastSaved) dismiss(lastSaved);
    lastSaved = toast({ kind: "success", message, ttl: 3000 });
  }, [toast, dismiss]);
}

/** A preference kept in this browser that saves at once, with the quiet "Saved". */
export function useSavedPref<K extends keyof Prefs>(k: K): [Prefs[K], (v: Prefs[K]) => void] {
  const [v, set] = usePref(k);
  const saved = useSaved();
  return [v, (x) => { set(x); saved(); }];
}

/**
 * Runs one action of a card: busy while it runs, its error as a note in the card (`note`), its success as a toast.
 * Resolves to whether it worked.
 */
export function useRun() {
  const saved = useSaved();
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const run = useCallback(async (fn: () => Promise<unknown>, ok?: string): Promise<boolean> => {
    setErr(""); setBusy(true);
    try { await fn(); if (ok) saved(ok); return true; }
    catch (e: any) { setErr(e?.message || String(e)); return false; }
    finally { setBusy(false); }
  }, [saved]);
  const note = err ? <div className="note error" role="alert">{err}</div> : null;
  return { run, busy, err, setErr, note };
}
