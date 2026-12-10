import { useEffect, useRef, useState } from "react";
import type { AccountSummary, Identity } from "@brevduva/shared";
import { api, htmlToPlain, textToHtml } from "./api.ts";
import { RichEditor } from "./RichEditor.tsx";
import { signatureFrame, signaturePlain } from "./htmlSignature.ts";
import { SIGNATURE_PICTURES } from "./pictures.ts";
import { Icon } from "./icons.tsx";
import { useDialog } from "./ui.tsx";
import { Field, SaveBar, confirmDiscard, useRun, useUnsaved } from "./settingsKit.tsx";

/** A live preview of an HTML signature, in a frame where nothing can run (as it appears in messages). */
function SignaturePreview({ html }: { html: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const t = setTimeout(() => { box.current?.replaceChildren(signatureFrame(html, "Signature preview")); }, 250);
    return () => clearTimeout(t);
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
  useUnsaved(touched, `the signature for ${identity.email}`, "You changed the signature but haven't saved it.");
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
  }, "Signature saved");
  const edit = (fn: () => void) => { fn(); setTouched(true); };
  const toEditor = () => edit(() => { setAsHtml(false); setPasted(false); setEditorKey((k) => k + 1); });
  return (
    <div className="subcard">
      <h4 className="settings-subhead">Signature for {identity.email}</h4>
      <Field group label="Rich signature" hint={asHtml
        ? "HTML, used in HTML emails exactly as the preview shows. Scripts and forms are removed when you save."
        : "Used in HTML emails. A small picture such as a logo is fine; big ones are made smaller. Paste HTML to use it as it is."}>
        {asHtml ? (
          <>
            {pasted && <div className="note">Pasted as HTML, so its layout is kept. The preview shows how it looks in your emails.</div>}
            <textarea aria-label="Signature HTML" className="code" rows={8} spellCheck={false} value={html} onChange={(e) => edit(() => { setHtml(e.target.value); setPasted(false); })} placeholder="<table>…</table>" />
            <span className="field-label">Preview</span>
            <SignaturePreview html={html} />
          </>
        ) : (
          <RichEditor key={editorKey} compact initialHtml={html || "<p></p>"} onChange={(v) => edit(() => setHtml(v.html))} pictures={SIGNATURE_PICTURES} onError={setErr}
            onPasteHtml={(h) => { edit(() => { setHtml(h); setAsHtml(true); setPasted(true); }); return true; }} />
        )}
        <div className="row">
          {asHtml
            ? <button className="btn sm" type="button" onClick={toEditor} title="The editor keeps text, links, lists and pictures; tables, colours and fonts are lost">Use the editor instead</button>
            : <button className="btn sm" type="button" onClick={() => edit(() => setAsHtml(true))}>Edit as HTML</button>}
        </div>
      </Field>
      <Field label="Plain-text signature" optional hint="Used for the plain-text part of every email. Left blank, it is made from the rich signature.">
        <textarea aria-label="Plain-text signature" rows={4} value={text} onChange={(e) => edit(() => { textTouched.current = true; setText(e.target.value); })} />
      </Field>
      <div className="row">
        <button className="btn sm" type="button" onClick={() => edit(() => { textTouched.current = true; setText(signaturePlain(html)); })}>Fill from rich signature</button>
        {!touched && <button className="btn sm" type="button" onClick={onCancel}>Close</button>}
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
  useUnsaved(dirty, `the sender address ${identity.email}`, "You changed its name or address but haven't saved them.");
  const valid = !!name.trim() && email.includes("@") && (!replyTo.trim() || replyTo.includes("@"));
  const save = () => run(async () => { await api(`${base}/${identity.id}`, { method: "PATCH", body: JSON.stringify({ name, email, replyTo: replyTo.trim() }) }); onSaved(); }, "Sender address saved");
  return (
    <div className="subcard">
      <div className="form-grid g2">
        <Field label="Name shown to recipients" hint="Appears in the From line of mail you send from this address."><input aria-label="Name shown to recipients" value={name} onChange={(e) => setName(e.target.value)} /></Field>
        <Field label="Email address" hint="Your mail server must allow you to send as this address."><input aria-label="Sender email address" type="email" value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
        <Field label="Reply-To address" optional hint="Leave blank to get replies at the address above."><input aria-label="Reply-To address" type="email" placeholder={email} value={replyTo} onChange={(e) => setReplyTo(e.target.value)} /></Field>
      </div>
      {!dirty && <div className="row"><button className="btn sm" type="button" onClick={onCancel}>Close</button></div>}
      {note}
      {dirty && <SaveBar busy={busy} canSave={valid} onDiscard={onCancel} onSave={save} />}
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
  const act = async (fn: () => Promise<unknown>, ok: string) => { if (await run(fn, ok)) onChanged(); };
  const done = () => { setOpen(null); onChanged(); };
  // opening another editor (or closing this one) with unsaved edits asks first
  const toggle = async (id: string, what: "details" | "signature") => {
    if (await confirmDiscard(dialog)) setOpen(open?.id === id && open.what === what ? null : { id, what });
  };
  const remove = async (i: Identity) => {
    if (await dialog.confirm({ title: `Remove the sender address ${i.email}?`, message: "Its name, signature and Reply-To address are removed. You can add the address again.", confirmLabel: "Remove", danger: true }))
      await act(() => api(`${base}/${i.id}`, { method: "DELETE" }), `Removed ${i.email}`);
  };

  return (
    <div className="stack">
      <section className="card">
        <h3>Sender addresses</h3>
        <p className="hint">
          You can send mail from each of these. The <b>default</b> is preselected when you write a new message; you can pick another in the From line of the composer.
          Each address has its own name, signature and optional Reply-To address.
        </p>
        <div className="list">
          {account.identities.map((i) => (
            <div key={i.id} className="list-row">
              <div className="list-row-main">
                <div className="list-row-title">
                  <b>{i.name}</b> <span className="hint">&lt;{i.email}&gt;</span>
                  {i.isDefault && <span className="chip on">Default</span>}
                  {(i.signatureHtml || i.signatureText) && <span className="chip">Signature</span>}
                </div>
                {i.replyTo && <div className="hint">Replies go to {i.replyTo}</div>}
                <div className="row list-row-actions">
                  <button className="btn sm" aria-expanded={open?.id === i.id && open.what === "details"} onClick={() => toggle(i.id, "details")}>Edit name and address</button>
                  <button className="btn sm" aria-expanded={open?.id === i.id && open.what === "signature"} onClick={() => toggle(i.id, "signature")}>
                    {i.signatureHtml || i.signatureText ? "Edit signature" : "Add signature"}
                  </button>
                  {!i.isDefault && <button className="btn sm" disabled={busy} onClick={() => act(() => api(`${base}/${i.id}`, { method: "PATCH", body: JSON.stringify({ isDefault: true }) }), `${i.email} is the default now`)}>Make default</button>}
                  {account.identities.length > 1 && <button className="btn sm danger" disabled={busy} onClick={() => remove(i)}>Remove…</button>}
                </div>
                {open?.id === i.id && open.what === "details" && <IdentityDetails identity={i} base={base} onSaved={done} onCancel={() => setOpen(null)} />}
                {open?.id === i.id && open.what === "signature" && <SignatureEditor identity={i} base={base} onSaved={done} onCancel={() => setOpen(null)} />}
              </div>
            </div>
          ))}
        </div>
      </section>

      <section className="card">
        <h3>Add another sender address</h3>
        <div className="form-grid g2">
          <Field label="Name shown to recipients"><input aria-label="New sender name" value={name} onChange={(e) => setName(e.target.value)} /></Field>
          <Field label="Email address" hint="An alias or another address you may send as."><input aria-label="New sender address" type="email" placeholder="alias@example.com" value={email} onChange={(e) => setEmail(e.target.value)} /></Field>
          <Field label="Reply-To address" optional hint="Leave blank to get replies at the address above."><input aria-label="New Reply-To address" type="email" value={replyTo} onChange={(e) => setReplyTo(e.target.value)} /></Field>
        </div>
        <div>
          <button className="btn primary" disabled={busy || !email.includes("@") || !name.trim() || (!!replyTo.trim() && !replyTo.includes("@"))}
            onClick={() => act(async () => { await api(base, { method: "POST", body: JSON.stringify({ name, email, replyTo: replyTo.trim() }) }); setEmail(""); setReplyTo(""); }, `Added ${email}`)}><Icon name="plus" size={16} /> Add address</button>
        </div>
        <p className="hint sm">If your mail server does not allow you to send as an address, it will reject mail sent from it.</p>
        {note}
      </section>
    </div>
  );
}
