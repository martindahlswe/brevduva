import { useEffect, useRef, useState } from "react";
import type { AccountSummary, Identity, SharedSender } from "@brevduva/shared";
import { api, htmlToPlain, textToHtml, type Folder } from "./api.ts";
import { sentFolderChoices } from "./sentCopy.ts";
import { RichEditor } from "./RichEditor.tsx";
import { signatureFrame, signaturePlain } from "./htmlSignature.ts";
import { SIGNATURE_PICTURES } from "./pictures.ts";
import { Icon } from "./icons.tsx";
import { useDialog } from "./ui.tsx";
import { Field, SaveBar, confirmDiscard, useRun, useUnsaved } from "./settingsKit.tsx";
import { t, tNode } from "./i18n.ts";

/** A live preview of an HTML signature, in a frame where nothing can run (as it appears in messages). */
function SignaturePreview({ html }: { html: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const timer = setTimeout(() => { box.current?.replaceChildren(signatureFrame(html, t("Signature preview"))); }, 250);
    return () => clearTimeout(timer);
  }, [html]);
  return <div ref={box} className="html-sig html-sig-preview" />;
}

/**
 * Signature for one sender address: rich (HTML) plus an optional plain-text version for the text part of emails. The rich
 * one is written in the editor, or entered as HTML (pasted from a signature generator or another mail program), which is
 * kept exactly as it is because the editor would simplify tables and styles.
 */
function SignatureEditor({ identity, base, onSaved, onCancel }: { identity: Identity; base: string; onSaved: () => void; onCancel: () => void }) {
  const [html, setHtml] = useState(identity.signatureHtml || (identity.signatureText ? textToHtml(identity.signatureText) : ""));
  const [asHtml, setAsHtml] = useState(!!identity.signatureIsHtml);
  const [pasted, setPasted] = useState(false);
  const [editorKey, setEditorKey] = useState(0); // remounts the editor when switching back to it with new content
  const [text, setText] = useState(identity.signatureText);
  const [touched, setTouched] = useState(false); // changed here since it was opened: the save bar shows
  const { run, busy, note, setErr } = useRun();
  useUnsaved(touched, t("the signature for {address}", { address: identity.email }), t("You changed the signature but haven't saved it."));
  // The plain-text signature follows the rich one when it was only a copy of it (or the rich one was made from it) and was
  // not edited here: changing the rich signature alone would otherwise leave the old one in the text part of every email.
  const [initialHtml] = useState(html);
  const textTouched = useRef(false);
  const same = (a: string, b: string) => a.replace(/\s+/g, " ").trim() === b.replace(/\s+/g, " ").trim();
  const save = () => run(async () => {
    const empty = !htmlToPlain(html).trim() && !/<img\b/i.test(html);
    const copied = !identity.signatureHtml || same(identity.signatureText, signaturePlain(initialHtml));
    const followRich = !textTouched.current && html !== initialHtml && copied;
    const signatureText = followRich || !text.trim() ? "" : text;
    await api(`${base}/${identity.id}`, { method: "PATCH", body: JSON.stringify({ signatureHtml: empty ? "" : html, signatureIsHtml: asHtml && !empty, signatureText }) });
    setTouched(false);
    onSaved();
  }, t("Signature saved"));
  const edit = (fn: () => void) => { fn(); setTouched(true); };
  const toEditor = () => edit(() => { setAsHtml(false); setPasted(false); setEditorKey((k) => k + 1); });
  return (
    <div className="subcard">
      <h4 className="settings-subhead">{t("Signature for {address}", { address: identity.email })}</h4>
      <Field group label={t("Rich signature")} hint={asHtml
        ? t("HTML, used in HTML emails exactly as the preview shows. Scripts and forms are removed when you save.")
        : t("Used in HTML emails. A small picture such as a logo is fine; big ones are made smaller. Paste HTML to use it as it is.")}>
        {asHtml ? (
          <>
            {pasted && <div className="note">{t("Pasted as HTML, so its layout is kept. The preview shows how it looks in your emails.")}</div>}
            <textarea aria-label={t("Signature HTML")} className="code" rows={8} spellCheck={false} value={html} onChange={(e) => edit(() => { setHtml(e.target.value); setPasted(false); })} placeholder="<table>…</table>" />
            <span className="field-label">{t("Preview")}</span>
            <SignaturePreview html={html} />
          </>
        ) : (
          <RichEditor key={editorKey} compact initialHtml={html || "<p></p>"} onChange={(v) => edit(() => setHtml(v.html))} pictures={SIGNATURE_PICTURES} onError={setErr}
            onPasteHtml={(h) => { edit(() => { setHtml(h); setAsHtml(true); setPasted(true); }); return true; }} />
        )}
        <div className="row">
          {asHtml
            ? <button className="btn sm" type="button" onClick={toEditor} title={t("The editor keeps text, links, lists and pictures; tables, colours and fonts are lost")}>{t("Use the editor instead")}</button>
            : <button className="btn sm" type="button" onClick={() => edit(() => setAsHtml(true))}>{t("Edit as HTML")}</button>}
        </div>
      </Field>
      <Field label={t("Plain-text signature")} optional hint={t("Used for the plain-text part of every email. Left blank, it is made from the rich signature.")}>
        <textarea aria-label={t("Plain-text signature")} rows={4} value={text} onChange={(e) => edit(() => { textTouched.current = true; setText(e.target.value); })} />
      </Field>
      <div className="row">
        <button className="btn sm" type="button" onClick={() => edit(() => { textTouched.current = true; setText(signaturePlain(html)); })}>{t("Fill from rich signature")}</button>
        {!touched && <button className="btn sm" type="button" onClick={onCancel}>{t("Close")}</button>}
      </div>
      {note}
      {touched && <SaveBar busy={busy} onDiscard={onCancel} onSave={save} />}
    </div>
  );
}

/** Edit the name recipients see, and the address, of one sender address. */
function IdentityDetails({ identity, base, onSaved, onCancel }: { identity: Identity; base: string; onSaved: () => void; onCancel: () => void }) {
  const [name, setName] = useState(identity.name);
  const [email, setEmail] = useState(identity.email);
  const [replyTo, setReplyTo] = useState(identity.replyTo);
  const { run, busy, note } = useRun();
  const dirty = name !== identity.name || email !== identity.email || replyTo !== identity.replyTo;
  useUnsaved(dirty, t("the sender address {address}", { address: identity.email }), t("You changed its name or address but haven't saved them."));
  const valid = !!name.trim() && email.includes("@") && (!replyTo.trim() || replyTo.includes("@"));
  const save = () => run(async () => { await api(`${base}/${identity.id}`, { method: "PATCH", body: JSON.stringify({ name, email, replyTo: replyTo.trim() }) }); onSaved(); }, t("Sender address saved"));
  return (
    <div className="subcard">
      <div className="form-grid g2">
        <Field label={t("Name shown to recipients")} hint={t("Appears in the From line of mail you send from this address.")}><input aria-label={t("Name shown to recipients")} value={name} onChange={(e) => setName(e.target.value)} /></Field>
        <Field label={t("Email address")} hint={t("Your mail server must allow you to send as this address.")}><input aria-label={t("Sender email address")} type="email" value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
        <Field label={t("Reply-To address")} optional hint={t("Leave blank to get replies at the address above.")}><input aria-label={t("Reply-To address")} type="email" placeholder={email} value={replyTo} onChange={(e) => setReplyTo(e.target.value)} /></Field>
      </div>
      {!dirty && <div className="row"><button className="btn sm" type="button" onClick={onCancel}>{t("Close")}</button></div>}
      {note}
      {dirty && <SaveBar busy={busy} canSave={valid} onDiscard={onCancel} onSave={save} />}
    </div>
  );
}

/**
 * A shared mailbox you can read, offered once as a sender address: its address (from the mail in its Inbox, and only
 * when that is clear) can be changed before adding it. Adding it, or No thanks, is remembered and it isn't offered again.
 */
function SharedSuggestion({ s, account, onDone }: { s: SharedSender; account: AccountSummary; onDone: (added: boolean) => void }) {
  const [email, setEmail] = useState(s.address);
  const { run, busy, note } = useRun();
  const base = `/accounts/${account.id}`;
  const name = s.name ? s.name.charAt(0).toUpperCase() + s.name.slice(1) : email.split("@")[0]!;
  const add = () => run(async () => {
    await api(`${base}/identities`, { method: "POST", body: JSON.stringify({ name, email: email.trim(), sentFolder: s.sentFolder ?? "", sharedRoot: s.root }) });
    onDone(true);
  }, t("Added {address}", { address: email.trim() }));
  const decline = () => run(async () => {
    await api(`${base}/shared-senders/decline`, { method: "POST", body: JSON.stringify({ root: s.root }) });
    onDone(false);
  });
  return (
    <div className="subcard shared-suggest" role="group" aria-label={t("Suggested sender address")}>
      <div>{tNode("You can read {address}. Send from it too?", { address: <b>{s.address}</b> })}</div>
      <div className="row">
        <input aria-label={t("Address to send from")} type="email" className="w-medium" value={email} onChange={(e) => setEmail(e.target.value)} />
        <button className="btn primary sm" disabled={busy || !email.includes("@")} onClick={add}>{t("Add")}</button>
        <button className="btn sm ghost" disabled={busy} onClick={decline}>{t("No thanks")}</button>
      </div>
      <p className="hint sm">{s.sentFolder
        ? t("Mail you send from it is saved in {folder}.", { folder: s.sentFolder })
        : t("Mail you send from it is saved in your own Sent folder.")}</p>
      {note}
    </div>
  );
}

/** Where one sender address keeps its sent mail: your own Sent, or another folder (a shared mailbox's Sent). */
function SentFolderPicker({ identity, folders, base, onSaved }: { identity: Identity; folders: Folder[]; base: string; onSaved: () => void }) {
  const { run, busy, note } = useRun();
  const value = identity.sentFolder ?? "";
  const change = (sentFolder: string) => run(async () => {
    await api(`${base}/${identity.id}`, { method: "PATCH", body: JSON.stringify({ sentFolder }) });
    onSaved();
  }, t("Saved"));
  return (
    <div className="row sent-folder">
      <label className="hint" htmlFor={`sent-${identity.id}`}>{t("Save sent copies in")}</label>
      <select id={`sent-${identity.id}`} className="w-medium" value={value} disabled={busy} onChange={(e) => change(e.target.value)}>
        {sentFolderChoices(folders, value).map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
      {note}
    </div>
  );
}

/** All sender addresses of an account: names, default, signatures, add and remove. */
export function IdentityEditor({ account, onChanged }: { account: AccountSummary; onChanged: () => void }) {
  const dialog = useDialog();
  const first = account.identities.find((i) => i.isDefault) ?? account.identities[0];
  const [name, setName] = useState(first?.name ?? account.name);
  const [email, setEmail] = useState("");
  const [replyTo, setReplyTo] = useState("");
  const { run, busy, note } = useRun();
  const [open, setOpen] = useState<{ id: string; what: "details" | "signature" } | null>(null);
  const base = `/accounts/${account.id}/identities`;
  // the account's folders, for where each address keeps its sent mail
  const [folders, setFolders] = useState<Folder[]>([]);
  useEffect(() => { api<Folder[]>(`/accounts/${account.id}/folders`).then(setFolders, () => {}); }, [account.id]);
  // shared mailboxes to offer as sender addresses (asked of the mail server; nothing shows when it can't be reached)
  const [shared, setShared] = useState<SharedSender[]>([]);
  useEffect(() => { api<SharedSender[]>(`/accounts/${account.id}/shared-senders`).then(setShared, () => {}); }, [account.id]);
  const act = async (fn: () => Promise<unknown>, ok: string) => { if (await run(fn, ok)) onChanged(); };
  const done = () => { setOpen(null); onChanged(); };
  // opening another editor (or closing this one) with unsaved edits asks first
  const toggle = async (id: string, what: "details" | "signature") => {
    if (await confirmDiscard(dialog)) setOpen(open?.id === id && open.what === what ? null : { id, what });
  };
  const remove = async (i: Identity) => {
    if (await dialog.confirm({ title: t("Remove the sender address {address}?", { address: i.email }), message: t("Its name, signature and Reply-To address are removed. You can add the address again."), confirmLabel: t("Remove"), danger: true }))
      await act(() => api(`${base}/${i.id}`, { method: "DELETE" }), t("Removed {address}", { address: i.email }));
  };

  return (
    <div className="stack">
      <section className="card">
        <h3 className="same">{t("Sender addresses")}</h3>
        <p className="hint">
          {tNode("You can send mail from each of these. The {default} is preselected when you write a new message; you can pick another in the From line of the composer.", { default: <b>{t("default")}</b> })}{" "}
          {t("Each address has its own name, signature and optional Reply-To address.")}
        </p>
        {shared[0] && <SharedSuggestion key={shared[0].root} s={shared[0]} account={account}
          onDone={(added) => { setShared((l) => l.slice(1)); if (added) onChanged(); }} />}
        <div className="list">
          {account.identities.map((i) => (
            <div key={i.id} className="list-row">
              <div className="list-row-main">
                <div className="list-row-title">
                  <b>{i.name}</b> <span className="hint">&lt;{i.email}&gt;</span>
                  {i.isDefault && <span className="chip on">{t("Default")}</span>}
                  {(i.signatureHtml || i.signatureText) && <span className="chip">{t("Signature")}</span>}
                </div>
                {i.replyTo && <div className="hint">{t("Replies go to {address}", { address: i.replyTo })}</div>}
                <SentFolderPicker identity={i} folders={folders} base={base} onSaved={onChanged} />
                <div className="row list-row-actions">
                  <button className="btn sm" aria-expanded={open?.id === i.id && open.what === "details"} onClick={() => toggle(i.id, "details")}>{t("Edit name and address")}</button>
                  <button className="btn sm" aria-expanded={open?.id === i.id && open.what === "signature"} onClick={() => toggle(i.id, "signature")}>
                    {i.signatureHtml || i.signatureText ? t("Edit signature") : t("Add signature")}
                  </button>
                  {!i.isDefault && <button className="btn sm" disabled={busy} onClick={() => act(() => api(`${base}/${i.id}`, { method: "PATCH", body: JSON.stringify({ isDefault: true }) }), t("{address} is the default now", { address: i.email }))}>{t("Make default")}</button>}
                  {account.identities.length > 1 && <button className="btn sm danger" disabled={busy} aria-label={t("Remove {name}…", { name: i.email })} onClick={() => remove(i)}>{t("Remove…")}</button>}
                </div>
                {open?.id === i.id && open.what === "details" && <IdentityDetails identity={i} base={base} onSaved={done} onCancel={() => setOpen(null)} />}
                {open?.id === i.id && open.what === "signature" && <SignatureEditor identity={i} base={base} onSaved={done} onCancel={() => setOpen(null)} />}
              </div>
            </div>
          ))}
        </div>
      </section>

      <section className="card">
        <h3>{t("Add another sender address")}</h3>
        <div className="form-grid g2">
          <Field label={t("Name shown to recipients")}><input aria-label={t("New sender name")} value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <Field label={t("Email address")} hint={t("An alias or another address you may send as.")}><input aria-label={t("New sender address")} type="email" placeholder="alias@example.com" value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
          <Field label={t("Reply-To address")} optional hint={t("Leave blank to get replies at the address above.")}><input aria-label={t("New Reply-To address")} type="email" value={replyTo} onChange={(e) => setReplyTo(e.target.value)} /></Field>
        </div>
        <div>
          <button className="btn primary" disabled={busy || !email.includes("@") || !name.trim() || (!!replyTo.trim() && !replyTo.includes("@"))}
            onClick={() => act(async () => { await api(base, { method: "POST", body: JSON.stringify({ name, email, replyTo: replyTo.trim() }) }); setEmail(""); setReplyTo(""); }, t("Added {address}", { address: email }))}><Icon name="plus" size={16} /> {t("Add address")}</button>
        </div>
        <p className="hint sm">{t("If your mail server does not allow you to send as an address, it will reject mail sent from it.")}</p>
        {note}
      </section>
    </div>
  );
}
