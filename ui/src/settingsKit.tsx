import { cloneElement, isValidElement, useCallback, useEffect, useId, useRef, useState } from "react";
import { useDialog, useDismissToast, useToast } from "./ui.tsx";
import { usePref } from "./prefs.ts";
import type { Prefs } from "./prefs.ts";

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
  const name = <>{label}{optional && <span className="field-optional"> (optional)</span>}</>;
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

/** The connection security choices, in one order and wording wherever a server is entered. */
export const SECURITY_OPTIONS: ["tls" | "starttls" | "none", string][] = [["tls", "SSL/TLS"], ["starttls", "STARTTLS"], ["none", "None (not recommended)"]];

// ------------------------------------------------------------------ unsaved edits
interface Unsaved { what: string; message: string }
const unsaved = new Map<object, Unsaved>();

/** A form says it has unsaved edits: `what` names them in the question ("“Invoices”", "the account details"). */
export function useUnsaved(dirty: boolean, what: string, message = "You changed it but haven't saved it.") {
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
    title: one ? `Discard your changes to ${one.what}?` : "Discard your changes?",
    message: one ? one.message : `You changed ${list.map((u) => u.what).join(" and ")} but haven't saved them.`,
    cancelLabel: "Keep editing", confirmLabel: "Discard", danger: true,
  });
  if (ok) unsaved.clear(); // the forms go with the page
  return ok;
}

/** The bar under a form with unsaved edits. Sticks to the bottom of the settings page while it scrolls. */
export function SaveBar({ busy, canSave = true, text = "You have unsaved changes", saveLabel = "Save", onDiscard, onSave, children }: {
  busy?: boolean; canSave?: boolean; text?: string; saveLabel?: string; onDiscard: () => void; onSave: () => void;
  /** more buttons, before Discard (e.g. Test connection) */
  children?: React.ReactNode;
}) {
  return (
    <div className="save-bar" role="group" aria-label="Unsaved changes">
      <span className="save-bar-text">{text}</span>
      {children}
      <button type="button" className="btn" disabled={busy} onClick={onDiscard}>Discard</button>
      <button type="button" className="btn primary" disabled={busy || !canSave} onClick={onSave}>{busy ? "Saving…" : saveLabel}</button>
    </div>
  );
}

// ------------------------------------------------------------------ feedback
let lastSaved = 0;
/** The one quiet confirmation: a short success toast that replaces the one before it (so quick changes show one). */
export function useSaved() {
  const toast = useToast(), dismiss = useDismissToast();
  return useCallback((message = "Saved") => {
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
