import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { IconButton, useToast } from "./ui.tsx";
import { t } from "./i18n.ts";
import { runJob, useSmartFeature } from "./smart.ts";
import { cardToSave, fieldsOf, typeText, type Card } from "./contactList.ts";

/**
 * Contact details from signatures (smart features): one quiet line under the sender when someone in your contacts signs
 * with a phone number, title or company their card doesn't have. The service finds the signature and reads the phones
 * by code; the model only says which line is the title and which the company, and only the signature's own words are
 * kept (core smart/signature.rs). Review… shows each with a box to tick; Update contact saves the card the usual way.
 * × hides it for this message; "Never for …" for this person.
 */
export interface SignatureChange { field: "phone" | "title" | "org"; type?: string; value: string; was: string }
export interface SignatureResult { contact: { id: string; name: string } | null; changes: SignatureChange[] }

const HIDDEN_KEY = "brevduva.signatureHint.hidden";
const NEVER_KEY = "brevduva.signatureHint.never";
const MAX_KEPT = 300;
function list(key: string): string[] {
  try { const v = JSON.parse(localStorage.getItem(key) ?? "[]"); return Array.isArray(v) ? v.filter((x) => typeof x === "string") : []; } catch { return []; }
}
function keep(key: string, id: string) {
  const l = list(key).filter((x) => x !== id);
  l.push(id);
  try { localStorage.setItem(key, JSON.stringify(l.slice(-MAX_KEPT))); } catch { /* full: shown again next time */ }
}
/** People whose signatures are never offered (their cards' ids). */
export const neverFor = () => list(NEVER_KEY);

/** "a new mobile number and title" */
export function changesLine(changes: SignatureChange[]): string {
  const words = changes.map((c) => c.field === "title" ? t("title") : c.field === "org" ? t("company") : c.type === "mobile" ? t("mobile number") : t("phone number"));
  const unique = [...new Set(words)];
  return unique.length === 1 ? unique[0]! : t("{list} and {last}", { list: unique.slice(0, -1).join(", "), last: unique.at(-1)! });
}

/** The label of a change in the review: "Mobile", "Title", "Company". */
export function changeLabel(c: SignatureChange): string {
  return c.field === "title" ? t("Title") : c.field === "org" ? t("Company") : typeText(c.type ?? "") || t("Phone");
}

/** The card with the ticked changes: phones added, the title and company replaced. */
export function withChanges(card: Card, changes: SignatureChange[]): ReturnType<typeof cardToSave> {
  const f = fieldsOf(card);
  for (const c of changes) {
    if (c.field === "phone") f.phones = [...f.phones.filter((p) => p.value.trim()), { type: c.type ?? "", value: c.value }];
    else if (c.field === "title") f.title = c.value;
    else f.org = c.value;
  }
  return cardToSave(f, card);
}

export function SignatureHint({ messageId }: { messageId: string }) {
  const ready = useSmartFeature("smartSignatures");
  const toast = useToast();
  const [result, setResult] = useState<SignatureResult | null>(null);
  const [hidden, setHidden] = useState(() => list(HIDDEN_KEY).includes(messageId));
  const [open, setOpen] = useState(false);
  const [ticked, setTicked] = useState<boolean[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setResult(null); setOpen(false);
    setHidden(list(HIDDEN_KEY).includes(messageId));
    if (!ready || list(HIDDEN_KEY).includes(messageId)) return;
    let live = true;
    const job = runJob<SignatureResult>({ kind: "signature", messageIds: [messageId] }, () => {});
    job.done.then((j) => {
      const r = j.status === "done" ? j.result : null;
      if (!live || !r?.contact || !r.changes.length || neverFor().includes(r.contact.id)) return;
      setResult(r); setTicked(r.changes.map(() => true));
    }).catch(() => {});
    return () => { live = false; job.cancel(); };
  }, [messageId, ready]);

  if (!result?.contact || hidden || !ready) return null;
  const contact = result.contact;
  const first = contact.name.split(/\s+/)[0] || contact.name;
  const hide = () => { keep(HIDDEN_KEY, messageId); setHidden(true); };
  const never = () => { keep(NEVER_KEY, contact.id); setHidden(true); };
  const update = async () => {
    setBusy(true);
    try {
      const card = await api<Card>(`/addressbook/card?id=${encodeURIComponent(contact.id)}`);
      const body = withChanges(card, result.changes.filter((_, i) => ticked[i]));
      await api(`/addressbook/card?id=${encodeURIComponent(contact.id)}`, { method: "PUT", body: JSON.stringify({ ...body, etag: card.etag }) });
      toast({ kind: "success", message: t("Updated {name}", { name: contact.name }) });
      hide();
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
    setBusy(false);
  };
  return (
    <div className="smart-hint signature-hint" role="group" aria-label={t("New contact details")}>
      <div className="row-line">
        <Icon name="user" size={14} />
        <span className="what">{t("New in {name}'s signature: {what}", { name: first, what: changesLine(result.changes) })}</span>
        {!open && <button className="btn sm" onClick={() => setOpen(true)}>{t("Review…")}</button>}
        <IconButton icon="x" size={14} label={t("Not now")} onClick={hide} />
      </div>
      {open && (
        <div className="signature-review">
          <b>{t("Update {name}", { name: contact.name })}</b>
          {result.changes.map((c, i) => (
            <label key={i} className="check-row">
              <input type="checkbox" checked={ticked[i] ?? false} onChange={(e) => setTicked(ticked.map((x, j) => (j === i ? e.target.checked : x)))} />
              <span><span className="hint">{changeLabel(c)}</span> {c.value} <span className="hint sm">{c.was ? t("(was: {value})", { value: c.was }) : t("(new)")}</span></span>
            </label>
          ))}
          <div className="row">
            <button className="btn primary sm" disabled={busy || !ticked.some(Boolean)} onClick={update}>{t("Update contact")}</button>
            <button className="btn sm ghost" disabled={busy} onClick={never}>{t("Never for {name}", { name: first })}</button>
          </div>
          <span className="hint sm">{t("Read from the signature on this computer. It can be wrong.")}</span>
        </div>
      )}
    </div>
  );
}
