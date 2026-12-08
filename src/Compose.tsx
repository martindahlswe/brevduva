import { useEffect, useRef, useState } from "react";
import type { AccountSummary, Identity } from "@ncmail/shared";
// the file itself, so the composer does not pull in the schema library with the rest of the package
import { mentionsAttachment } from "@ncmail/shared/src/attachmentHint.ts";
import { api, attachmentRef, htmlToPlain, parseRecipients, textToHtml, uploadFile, fmtSize, type UploadedFile } from "./api.ts";
import { RichEditor, sigBlock, type EditorHandle, type EditorValue } from "./RichEditor.tsx";
import { RecipientInput, addRecipient, useChipDragging } from "./RecipientInput.tsx";
import { Icon } from "./icons.tsx";
import { IconButton, useDialog, useToast } from "./ui.tsx";
import { settingsPath, withMod } from "./wording.ts";
import { useNc } from "./nc.ts";
import { timeMenu, whenLabel } from "./schedule.tsx";
import { NcFilePicker, PickTime } from "./modals.tsx";
import { Menu } from "./ui.tsx";
import { getPref } from "./prefs.ts";
import { MESSAGE_PICTURES } from "./pictures.ts";
import { fmtTime } from "./format.ts";

export interface ComposeInit {
  accountId?: string; identityId?: string; to?: string; cc?: string; bcc?: string; subject?: string; body?: string;
  /** A line about who it is addressed to, shown while writing ("2 members have no email address and were left out"). */
  note?: string;
  /** Initial rich-text body (takes precedence over `body`). */
  html?: string;
  inReplyTo?: string; references?: string[]; attachments?: UploadedFile[];
  /** UID of an existing draft in the Drafts folder being edited. */
  draftUid?: number;
  /** Start with signing / encryption switched on (for example when replying to an encrypted message). */
  security?: SecurityChoice;
  /** Files in the user's Nextcloud to attach right away ("Send by mail" in Files). */
  ncFiles?: string[];
  /** Ask for a read receipt (when not given: the setting under Settings > Writing). */
  readReceipt?: boolean;
}
export interface Template { id: string; name: string; subject: string; html: string }
/** The body without the signature block, so a template does not carry one sender's signature to another. */
const withoutSignature = (html: string) => {
  const d = new DOMParser().parseFromString(`<body>${html}</body>`, "text/html");
  d.querySelectorAll("[data-signature]").forEach((n) => n.remove());
  return d.body.innerHTML;
};
/** What the person wrote themselves: without the signature, the quoted message or a forwarded one. */
const writtenText = (html: string) => {
  const d = new DOMParser().parseFromString(`<body>${html.replace(/<\/(p|li|div|h\d)>|<br\s*\/?>/gi, "\n$&")}</body>`, "text/html");
  d.querySelectorAll("[data-signature], blockquote").forEach((n) => n.remove());
  return (d.body.textContent ?? "").split("---------- Forwarded message ----------")[0]!;
};
export interface SecurityChoice { sign: boolean; encrypt: boolean; protocol: "pgp" | "smime" }
interface Caps { from: string; sign: Record<"pgp" | "smime", boolean>; drafts?: Record<"pgp" | "smime", boolean>; recipients: { email: string; pgp: boolean; smime: boolean }[] }
const PNAME = { pgp: "PGP", smime: "S/MIME" } as const;
export interface SentInfo { outboxId?: string; delay: number; scheduledFor?: string; snapshot: ComposeInit }

interface Att { key: string; id?: string; filename: string; size: number; progress: number; error?: string; abort?: () => void }
let attSeq = 0;

/** An address's signature as HTML: the rich one, or the plain one turned into paragraphs. */
const signatureOf = (i?: Identity) => (i?.signatureHtml?.trim() ? i.signatureHtml : i?.signatureText?.trim() ? textToHtml(i.signatureText) : "");
/** The signature was entered as HTML and is kept as it is in the message (see htmlSignature.ts). */
const sigAsHtml = (i?: Identity) => !!(i?.signatureIsHtml && i.signatureHtml?.trim());
const refresh = (delay = 1500) => setTimeout(() => window.dispatchEvent(new Event("ncmail:refresh")), delay);
const addrs = (s: string) => parseRecipients(s).map((r) => r.raw);

export function Compose({ accounts, init, undoSeconds, onSent, onClose, onChanged }: {
  accounts: AccountSummary[]; init: ComposeInit; undoSeconds: number; onSent: (s: SentInfo) => void; onClose: () => void; onChanged: () => void;
}) {
  // Every identity of every account is a possible sender; the account's default is preselected.
  const senders = accounts.flatMap((a) => a.identities.map((i) => ({ account: a, identity: i })));
  const initial =
    senders.find((s) => s.identity.id === init.identityId) ??
    senders.find((s) => s.account.id === (init.accountId ?? accounts[0]?.id) && s.identity.isDefault) ??
    senders[0];
  const dialog = useDialog();
  const toast = useToast();
  const fileInput = useRef<HTMLInputElement>(null);
  const [identityId, setIdentityId] = useState(initial?.identity.id ?? "");
  const sender = senders.find((s) => s.identity.id === identityId);
  const [to, setTo] = useState(init.to ?? "");
  const [cc, setCc] = useState(init.cc ?? "");
  const [bcc, setBcc] = useState(init.bcc ?? "");
  const [showCc, setShowCc] = useState(!!(init.cc || init.bcc));
  const [subject, setSubject] = useState(init.subject ?? "");
  const editorRef = useRef<EditorHandle>(null);
  // New mail, replies and forwards get the sender's signature (above the quoted text); reopened drafts already contain theirs.
  const baseHtml = init.html ?? textToHtml(init.body ?? "");
  const sig = signatureOf(initial?.identity);
  const sigHtml = sigBlock(sig, sigAsHtml(initial?.identity));
  const initialHtml = init.draftUid || !sig
    ? baseHtml
    : baseHtml.startsWith("<p></p>")
      ? "<p></p>" + sigHtml + baseHtml.slice("<p></p>".length)
      : baseHtml + sigHtml;
  // The body is not React state: serialising the whole document on every keystroke (and redrawing the composer) made typing slow.
  // It is read from the editor when something needs it (flushBody), and at the latest a moment after typing stops.
  const body = useRef<EditorValue>(null!);
  body.current ??= { html: initialHtml, text: init.html ? htmlToPlain(init.html) : init.body ?? "" };
  const templateable = (h: string) => !!htmlToPlain(withoutSignature(h)).trim();
  const [canTemplate, setCanTemplate] = useState(() => templateable(initialHtml));
  const [atts, setAtts] = useState<Att[]>(() => (init.attachments ?? []).map((a) => ({ key: `a${++attSeq}`, id: a.id, filename: a.filename, size: a.size, progress: 1 })));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [dragging, setDragging] = useState(false);
  const [status, setStatus] = useState(init.draftUid ? "Editing saved draft" : "");
  const nc = useNc();
  const [picker, setPicker] = useState(false);
  const [pickSend, setPickSend] = useState(false);
  const [readReceipt, setReadReceipt] = useState(() => init.readReceipt ?? getPref("readReceipt"));

  // ---- signing and encryption ----
  const memory = (id: string): SecurityChoice => { try { return JSON.parse(localStorage.getItem(`ncmail.sec.${id}`) ?? "null") ?? { sign: false, encrypt: false, protocol: "smime" }; } catch { return { sign: false, encrypt: false, protocol: "smime" }; } };
  const [sec, setSecState] = useState<SecurityChoice>(() => init.security ?? memory(initial?.identity.id ?? ""));
  const [secOpen, setSecOpen] = useState(!!(init.security?.sign || init.security?.encrypt));
  const [caps, setCaps] = useState<Caps | null>(null);
  // the draft is saved again, so turning encryption on or off applies to the copy on the server too
  const setSec = (next: SecurityChoice) => { setSecState(next); localStorage.setItem(`ncmail.sec.${identityId}`, JSON.stringify(next)); if (next.encrypt !== sec.encrypt || next.protocol !== sec.protocol) touch(); };

  // ---- draft autosave: debounced, serialised, replaces the previous server copy ----
  const draftUid = useRef<number | undefined>(init.draftUid);
  const draftAccount = useRef<string | undefined>(init.draftUid ? initial?.account.id : undefined);
  const dirty = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const chain = useRef<Promise<void>>(Promise.resolve());
  const latest = useRef({ identityId, to, cc, bcc, subject, text: body.current.text, html: body.current.html, atts, sender, sec, readReceipt });
  latest.current = { identityId, to, cc, bcc, subject, text: body.current.text, html: body.current.html, atts, sender, sec, readReceipt };
  /** Read the editor's text now, into `body` and `latest` (a new object: a kept version holds the old one). */
  const flushBody = () => {
    const v = editorRef.current?.getValue();
    if (!v || (v.html === body.current.html && v.text === body.current.text)) return body.current;
    body.current = v; latest.current = { ...latest.current, html: v.html, text: v.text };
    return v;
  };
  const bodyTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const edit = () => { touch(); clearTimeout(bodyTimer.current); bodyTimer.current = setTimeout(() => setCanTemplate(templateable(flushBody().html)), 300); };
  useEffect(() => () => clearTimeout(bodyTimer.current), []);
  const attRefs = (list: Att[]) => list.filter((a) => a.id).map((a) => attachmentRef({ id: a.id!, filename: a.filename }));
  const hasContent = () => { flushBody(); const l = latest.current; return !!(l.to || l.cc || l.bcc || l.subject || l.text.trim() || l.atts.length || /<img\b/i.test(l.html)); };
  // Changed since it was opened or last saved with "Save draft": closing then asks what to do.
  const edited = useRef(false);
  // The version the person chose to keep (a reopened draft, or the last "Save draft"); "Discard" on closing goes back to it.
  type Kept = { uid: number; account: string; l: typeof latest.current };
  const asking = useRef(false); // a question is open (closing or deleting): Esc and the buttons do not ask twice
  const kept = useRef<Kept | null>(init.draftUid && initial ? { uid: init.draftUid, account: initial.account.id, l: latest.current } : null);
  const postDraft = (l: typeof latest.current, replacesUid?: number) => api<{ uid: number | null }>(`/accounts/${l.sender!.account.id}/drafts`, {
    method: "POST",
    body: JSON.stringify({
      identityId: l.identityId, to: addrs(l.to), cc: addrs(l.cc), bcc: addrs(l.bcc), subject: l.subject, text: l.text, html: l.html,
      inReplyTo: init.inReplyTo, references: init.references ?? [], attachments: attRefs(l.atts), replacesUid, readReceipt: l.readReceipt,
      security: l.sec.encrypt ? { encrypt: true, protocol: l.sec.protocol } : undefined,
    }),
  });

  const saveDraft = () => {
    chain.current = chain.current.then(async () => {
      flushBody();
      const l = latest.current;
      if (!dirty.current || !l.sender || !hasContent()) return;
      dirty.current = false;
      setStatus("Saving draft…");
      try {
        const r = await postDraft(l, draftUid.current);
        draftUid.current = r.uid ?? undefined;
        draftAccount.current = l.sender.account.id;
        setStatus(`Draft saved ${fmtTime(new Date())}`);
        onChanged(); refresh();
      } catch (e: any) {
        dirty.current = true;
        setStatus(`Draft not saved: ${e.message}`);
      }
    });
    return chain.current;
  };
  const touch = () => { dirty.current = true; edited.current = true; clearTimeout(timer.current); timer.current = setTimeout(saveDraft, 4000); };
  useEffect(() => () => clearTimeout(timer.current), []);

  // Address fields: a chip can be moved between them from its menu, or dragged (Cc and Bcc show up while a chip is dragged).
  const chipDragging = useChipDragging();
  const fields = [
    { label: "To", value: to, set: setTo },
    { label: "Cc", value: cc, set: setCc },
    { label: "Bcc", value: bcc, set: setBcc },
  ];
  const fieldProps = (label: string) => {
    const f = fields.find((x) => x.label === label)!;
    return {
      label, value: f.value, accountId: sender?.account.id,
      onChange: (v: string) => { f.set(v); if (label !== "To") setShowCc(true); touch(); },
      moveTo: fields.filter((x) => x.label !== label).map((x) => ({
        label: x.label, add: (raw: string) => { x.set((v) => addRecipient(v, raw)); if (x.label !== "To") setShowCc(true); touch(); },
      })),
    };
  };

  const deleteServerDraft = async () => {
    await chain.current;
    if (draftUid.current && draftAccount.current) {
      await api(`/accounts/${draftAccount.current}/drafts/${draftUid.current}`, { method: "DELETE" }).catch(() => {});
      draftUid.current = undefined; onChanged(); refresh(500);
    }
  };

  const changeSender = async (id: string) => {
    const next = senders.find((s) => s.identity.id === id);
    if (next && draftAccount.current && next.account.id !== draftAccount.current) await deleteServerDraft(); // draft follows the account
    // Swap the signature: replace/remove the current block; if there is none, add the new one only when the previous sender had none either (otherwise the user deleted it on purpose).
    editorRef.current?.setSignature(signatureOf(next?.identity), !signatureOf(sender?.identity), sigAsHtml(next?.identity));
    setIdentityId(id); touch();
  };

  // "Save draft" in the footer: saves now and stays open; that version is the one kept if later changes are discarded
  const saveNow = async () => {
    clearTimeout(timer.current);
    if (!hasContent()) { setStatus("Nothing to save yet"); return; }
    const l = latest.current;
    dirty.current = true; await saveDraft();
    if (!dirty.current && draftUid.current && draftAccount.current) { kept.current = { uid: draftUid.current, account: draftAccount.current, l }; edited.current = false; }
  };
  // Back to the kept version: nothing to do if autosave has not replaced it yet, otherwise it is saved again over the autosaved copy.
  const restoreKept = async () => {
    await chain.current;
    const k = kept.current!;
    if (draftUid.current === k.uid && draftAccount.current === k.account) return;
    if (draftAccount.current !== k.account) await deleteServerDraft();
    const r = await postDraft(k.l, draftAccount.current === k.account ? draftUid.current : undefined);
    draftUid.current = r.uid ?? undefined; draftAccount.current = k.account; onChanged(); refresh(500);
  };
  // The trash button deletes the draft for good (a reopened one too), so it asks first, unless there is nothing to lose.
  // (Not the same as "Discard changes" on closing, which goes back to the saved version.)
  const discard = async () => {
    const saved = !!kept.current || !!draftUid.current;
    if (saved || hasContent()) {
      if (asking.current) return;
      asking.current = true;
      const ok = await dialog.confirm(saved
        ? { title: "Delete this draft?", message: "It is deleted from Drafts, with your changes. This cannot be undone.", confirmLabel: "Delete draft", danger: true }
        : { title: "Delete this message?", message: "What you wrote is not kept.", confirmLabel: "Delete", danger: true }).finally(() => { asking.current = false; });
      if (!ok) return;
    }
    clearTimeout(timer.current); dirty.current = false; atts.forEach((a) => a.abort?.()); await deleteServerDraft(); onClose();
  };
  // Esc, the X or a click outside: asks whether to keep the changes; untouched messages just close.
  const close = async () => {
    if (asking.current) return;
    clearTimeout(timer.current);
    const abortUploads = () => latest.current.atts.forEach((a) => !a.id && a.abort?.());
    if (!edited.current) { abortUploads(); onClose(); return; }
    if (!kept.current && !hasContent()) { dirty.current = false; abortUploads(); await deleteServerDraft(); onClose(); return; }
    asking.current = true;
    const choice = await dialog.choose({
      title: kept.current ? "Save your changes to this draft?" : "Save this draft?",
      message: kept.current ? "If you discard them, the draft stays as it was last saved." : "If you discard it, the message is deleted.",
      choices: [{ value: "save", label: "Save draft" }, { value: "discard", label: kept.current ? "Discard changes" : "Discard" }],
    }).finally(() => { asking.current = false; });
    if (!choice) { if (dirty.current) timer.current = setTimeout(saveDraft, 4000); return; }
    abortUploads();
    if (choice === "save") {
      await saveDraft();
      if (dirty.current && hasContent()) return; // not saved: the error is shown and the message stays open
    } else {
      dirty.current = false;
      if (!kept.current) await deleteServerDraft();
      else try { await restoreKept(); } catch (e: any) { setStatus(`Earlier version not restored: ${e.message}`); return; }
    }
    onClose();
  };

  // ---- attachments: uploaded as soon as they are added, with progress ----
  const attach = (files: FileList | File[] | null) => {
    for (const f of Array.from(files ?? [])) {
      const key = `a${++attSeq}`;
      const up = uploadFile(f, (p) => setAtts((cur) => cur.map((a) => (a.key === key ? { ...a, progress: p } : a))));
      setAtts((cur) => [...cur, { key, filename: f.name, size: f.size, progress: 0, abort: up.abort }]);
      up.promise.then((u) => { setAtts((cur) => cur.map((a) => (a.key === key ? { ...a, id: u.id, progress: 1, abort: undefined } : a))); touch(); })
        .catch((e) => setAtts((cur) => cur.map((a) => (a.key === key ? { ...a, error: e.message, abort: undefined } : a))));
    }
  };
  const attachFromNc = async (paths: string[]) => {
    setPicker(false);
    try {
      const ups = await api<UploadedFile[]>("/nextcloud/files/attach", { method: "POST", body: JSON.stringify({ paths }) });
      setAtts((cur) => [...cur, ...ups.map((u) => ({ key: `a${++attSeq}`, id: u.id, filename: u.filename, size: u.size, progress: 1 }))]); touch();
    } catch (e: any) { setErr(e.message); }
  };
  // "Send by mail" from Files: the files are fetched from Nextcloud as soon as the composer opens
  const ncStarted = useRef(false);
  useEffect(() => {
    if (ncStarted.current || !init.ncFiles?.length) return;
    ncStarted.current = true;
    attachFromNc(init.ncFiles);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  // templates: reusable messages, inserted where the cursor is
  const [templates, setTemplates] = useState<Template[] | null>(null);
  const loadTemplates = () => api<Template[]>("/templates").then(setTemplates).catch(() => setTemplates([]));
  useEffect(() => { loadTemplates(); }, []);
  const applyTemplate = (t: Template) => {
    editorRef.current?.insertHtml(t.html || "<p></p>");
    if (t.subject && !subject.trim()) setSubject(t.subject);
    touch();
  };
  const saveTemplate = async () => {
    const tpl = withoutSignature(flushBody().html);
    if (tpl.length > 200_000) { setErr("This message is too big to keep as a template. Pictures take a lot of room; remove them and try again."); return; }
    const name = await dialog.prompt({ title: "Save as a template", label: "Name", initial: subject.trim() || "Template", confirmLabel: "Save template" });
    if (!name) return;
    try {
      await api("/templates", { method: "POST", body: JSON.stringify({ name, subject, html: tpl }) });
      loadTemplates();
      toast({ kind: "success", message: `Saved template “${name}”` });
    } catch (e: any) { setErr(e.message); }
  };
  // a file of the kept version stays uploaded, so that version can still be saved again
  const removeAtt = (a: Att) => { a.abort?.(); if (a.id && !kept.current?.l.atts.some((k) => k.id === a.id)) api(`/uploads/${a.id}`, { method: "DELETE" }).catch(() => {}); setAtts((cur) => cur.filter((x) => x.key !== a.key)); touch(); };
  const uploading = atts.some((a) => !a.id && !a.error);

  const recipients = parseRecipients(`${to}, ${cc}, ${bcc}`);
  const allTo = recipients.filter((r) => r.valid).map((r) => r.address).join(",");
  useEffect(() => {
    if (!sender) return;
    const t = setTimeout(() => api<Caps>(`/accounts/${sender.account.id}/security?identityId=${identityId}&to=${encodeURIComponent(allTo)}`).then(setCaps).catch(() => {}), 250);
    return () => clearTimeout(t);
  }, [identityId, allTo, sender?.account.id]);
  const wants = sec.sign || sec.encrypt;
  const signOk = (p: "pgp" | "smime") => !!caps?.sign[p];
  const missing = (p: "pgp" | "smime") => (caps?.recipients ?? []).filter((r) => !r[p]).map((r) => r.email);
  const encOk = (p: "pgp" | "smime") => (caps?.recipients.length ?? 0) > 0 && missing(p).length === 0;
  const feasible = (p: "pgp" | "smime", c: SecurityChoice) => (!c.sign || signOk(p)) && (!c.encrypt || encOk(p));
  const secProblem = !wants || !caps ? null
    : sec.sign && !signOk(sec.protocol) ? `You have no ${PNAME[sec.protocol]} ${sec.protocol === "pgp" ? "key" : "certificate"} for ${caps.from}. Add one under ${settingsPath(sender?.account.name, "Encryption")}, or switch the type.`
    : sec.encrypt && !encOk(sec.protocol) ? (caps.recipients.length === 0 ? "Add a recipient to encrypt." : `No ${PNAME[sec.protocol]} ${sec.protocol === "pgp" ? "key" : "certificate"} for ${missing(sec.protocol).join(", ")}. Add theirs under ${settingsPath(sender?.account.name, "Encryption")}, or switch the type.`)
    : null;
  const toggle = (what: "sign" | "encrypt") => {
    const next = { ...sec, [what]: !sec[what] };
    // pick the type that works, if only one does
    if ((next.sign || next.encrypt) && !feasible(next.protocol, next)) { const other = next.protocol === "pgp" ? "smime" : "pgp"; if (feasible(other, next)) next.protocol = other; }
    setSec(next);
  };

  const invalid = recipients.filter((r) => !r.valid);
  const canSend = !busy && !!sender && parseRecipients(to).length > 0 && !uploading && !secProblem;

  const send = async (force = false, sendAt?: Date) => {
    if (!canSend) return;
    if (invalid.length) { setErr(`"${invalid[0]!.raw}" is not a valid address. Fix or remove it before sending.`); return; }
    if (!force && !subject.trim()) {
      const ok = await dialog.confirm({ title: "Send without a subject?", message: "This message has no subject.", confirmLabel: "Send anyway", cancelLabel: "Go back" });
      if (!ok) return;
    }
    const { html, text } = flushBody();
    if (!atts.some((a) => a.id) && mentionsAttachment(writtenText(html))) {
      const ok = await dialog.confirm({ title: "Send without an attachment?", message: "You mention an attachment, but nothing is attached.", confirmLabel: "Send anyway", cancelLabel: "Go back" });
      if (!ok) return;
    }
    setBusy(true); setErr(""); clearTimeout(timer.current);
    try {
      await chain.current; // let an in-flight draft save finish first so we know its UID
      const draft = draftAccount.current === sender!.account.id ? draftUid.current : undefined;
      const r = await api<{ queued?: boolean; outboxId?: string }>(`/accounts/${sender!.account.id}/send`, {
        method: "POST",
        body: JSON.stringify({
          identityId, to: addrs(to), cc: addrs(cc), bcc: addrs(bcc), subject, text, html,
          inReplyTo: init.inReplyTo, references: init.references ?? [], attachments: attRefs(atts), draftUid: draft, ...(sendAt ? { sendAt: sendAt.toISOString() } : { delaySeconds: undoSeconds }),
          security: wants ? sec : undefined, readReceipt,
        }),
      });
      dirty.current = false; onChanged(); refresh();
      onSent({
        outboxId: r.queued ? r.outboxId : undefined, delay: sendAt ? 0 : undoSeconds, scheduledFor: sendAt && +sendAt - Date.now() > 120_000 ? whenLabel(sendAt) : undefined,
        snapshot: { accountId: sender!.account.id, identityId, to, cc, bcc, subject, html, inReplyTo: init.inReplyTo, references: init.references,
          attachments: atts.filter((a) => a.id).map((a) => ({ id: a.id!, filename: a.filename, size: a.size, contentType: "" })), draftUid: draft, security: wants ? sec : undefined, readReceipt },
      });
      onClose();
    } catch (e: any) { setErr(e.message?.includes("Invalid input") ? "Check the recipients: at least one valid address is required." : e.message); }
    setBusy(false);
  };

  // Ctrl/⌘+Enter sends, Ctrl/⌘+S saves the draft, Esc closes (asking about the draft when something changed).
  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  keys.current = (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") { e.preventDefault(); send(); }
    // ⌘S / Ctrl+S saves the draft (instead of the browser saving the page)
    else if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") { e.preventDefault(); saveNow(); }
    // in Safari the editor marks every Esc as handled, though it does nothing with it
    else if (e.key === "Escape" && (!e.defaultPrevented || (e.target as Element | null)?.closest?.(".ProseMirror"))) close();
  };
  useEffect(() => { const h = (e: KeyboardEvent) => keys.current(e); window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className="modal" role="dialog" aria-label="New message"
        onDragOver={(e) => { if (e.dataTransfer.types.includes("Files")) { e.preventDefault(); setDragging(true); } }}
        onDragLeave={(e) => { if (e.currentTarget === e.target || !e.currentTarget.contains(e.relatedTarget as Node)) setDragging(false); }}
        onDrop={(e) => { if (e.dataTransfer.files.length && !e.defaultPrevented) { e.preventDefault(); attach(e.dataTransfer.files); } setDragging(false); }}>
        {pickSend && <PickTime title="Send at" onPick={(d) => { setPickSend(false); send(false, d); }} onClose={() => setPickSend(false)} />}
        {picker && <NcFilePicker mode="files" title="Attach from Nextcloud" onPick={attachFromNc} onClose={() => setPicker(false)} />}
        {dragging && <div className="drop-overlay"><Icon name="upload" size={28} />Drop files to attach, or drop pictures on the text to put them in it</div>}
        <div className="modal-head">
          <b>{subject.trim() || "New message"}</b>
          <span className="hint compose-status">{status}</span>
          <IconButton icon="x" label="Close" hint="Esc" onClick={close} />
        </div>
        <div className="modal-body">
          <div className="from-row">
            <span className="hint">From</span>
            {senders.length > 1 ? (
              <select aria-label="From" value={identityId} onChange={(e) => changeSender(e.target.value)}>
                {senders.map(({ account, identity }) => (
                  <option key={identity.id} value={identity.id}>
                    {identity.name} &lt;{identity.email}&gt;{identity.isDefault ? " (default)" : ""}{accounts.length > 1 ? ` · ${account.name}` : ""}
                  </option>
                ))}
              </select>
            ) : <span>{sender ? `${sender.identity.name} <${sender.identity.email}>` : "No sender address configured"}</span>}
            {sender?.identity.replyTo && <span className="hint compose-replyto" title={`Set under ${settingsPath(sender.account.name, "Sender addresses")}`}>Replies go to {sender.identity.replyTo}</span>}
          </div>
          <div className="rcpt-row">
            <span className="hint">To</span>
            <div style={{ display: "flex", gap: 6, alignItems: "flex-start" }}>
              <div style={{ flex: 1, minWidth: 0 }}><RecipientInput {...fieldProps("To")} autoFocus={!init.to} /></div>
              {!showCc && !chipDragging && <button type="button" className="btn sm ghost" onClick={() => setShowCc(true)}>Cc / Bcc</button>}
            </div>
          </div>
          {(showCc || chipDragging) && (
            <>
              <div className="rcpt-row"><span className="hint">Cc</span><RecipientInput {...fieldProps("Cc")} /></div>
              <div className="rcpt-row"><span className="hint">Bcc</span><RecipientInput {...fieldProps("Bcc")} /></div>
            </>
          )}
          <div className="rcpt-row"><span className="hint">Subject</span><input aria-label="Subject" value={subject} onChange={(e) => { setSubject(e.target.value); touch(); }} /></div>
          <RichEditor ref={editorRef} initialHtml={initialHtml} autofocus={init.to ? "start" : false} pictures={MESSAGE_PICTURES} onError={setErr}
            onEdit={edit} />
          {atts.length > 0 && (
            <div className="att-list">
              {atts.map((a) => (
                <span className={`att${a.error ? " err" : ""}`} key={a.key} title={a.error ?? a.filename}>
                  <Icon name="paperclip" size={14} />
                  <span className="att-name">{a.filename}</span>
                  <span className="hint">{a.error ? "failed" : fmtSize(a.size)}</span>
                  <button type="button" className="btn icon sm ghost" aria-label={`Remove ${a.filename}`} onClick={() => removeAtt(a)}><Icon name="x" size={13} /></button>
                  {!a.id && !a.error && <span className="att-bar" style={{ width: `${Math.round(a.progress * 100)}%` }} />}
                </span>
              ))}
            </div>
          )}
          {(secOpen || wants) && (
            <div className="sec-box">
              <div className="sec-opts">
                <label className="check-row"><input type="checkbox" checked={sec.sign} onChange={() => toggle("sign")} /><span><b>Sign</b> <span className="hint">proves it is from you</span></span></label>
                <label className="check-row"><input type="checkbox" checked={sec.encrypt} onChange={() => toggle("encrypt")} /><span><b>Encrypt</b> <span className="hint">only the recipients can read it</span></span></label>
                <div className="seg" role="group" aria-label="Type" style={{ marginLeft: "auto" }}>
                  {(["smime", "pgp"] as const).map((p) => <button key={p} type="button" className={sec.protocol === p ? "on" : ""} onClick={() => setSec({ ...sec, protocol: p })} title={`${caps ? (signOk(p) ? "You can sign with this" : "No key of this type for your address") : ""}`}>{PNAME[p]}</button>)}
                </div>
              </div>
              {secProblem && <div className="note warning">{secProblem}</div>}
              {wants && !secProblem && caps && (
                <div className="hint compose-note">
                  {sec.sign && <>Signed as {caps.from} ({PNAME[sec.protocol]}). </>}{sec.encrypt && <>Encrypted for {caps.recipients.map((r) => r.email).join(", ")} and you. {caps.drafts?.[sec.protocol] ? "Drafts are saved encrypted to your own key." : "Drafts are saved on your mail server without encryption."}</>}
                </div>
              )}
            </div>
          )}
          {init.note && <div className="hint compose-note" role="status">{init.note}</div>}
          {readReceipt && <div className="hint compose-note">A read receipt is requested. The recipient's mail program may ask them first, or not send one.</div>}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot">
          <div className="row">
            {/* Send, with sending later on its arrow */}
            <div className="split-btn">
              <button className="btn primary" disabled={!canSend} onClick={() => send()} title={`Send (${withMod("Enter")})`}>
                <Icon name="send" size={15} />{busy ? "Sending…" : uploading ? "Uploading…" : "Send"}
              </button>
              <Menu icon="chevronDown" iconOnly variant="primary" label="Send later" disabled={!canSend} items={timeMenu((d) => send(false, d), () => setPickSend(true))} />
            </div>
            <span className="foot-sep" />
            {/* attaching | how the message is written and protected: icons, each named in its tooltip */}
            <button type="button" className="btn ghost icon" title="Attach files (or drop them here)" aria-label="Attach files" onClick={() => fileInput.current?.click()}><Icon name="paperclip" size={16} /></button>
            <input ref={fileInput} type="file" multiple hidden tabIndex={-1} onChange={(e) => { attach(e.target.files); e.target.value = ""; }} />
            {nc.connected && <button type="button" className="btn ghost icon" title="Attach from Nextcloud…" aria-label="Attach from Nextcloud…" onClick={() => setPicker(true)}><Icon name="cloud" size={16} /></button>}
            <Menu icon="file" iconOnly label="Templates" title="Templates: insert one, or save this message as one" filterable items={[
              ...(templates ?? []).map((t) => ({ label: t.name, onClick: () => applyTemplate(t) })),
              ...(templates && templates.length === 0 ? [{ label: "No templates yet", disabled: true }] : []),
              { label: "", divider: true },
              { label: "Save this message as a template…", icon: "plus" as const, onClick: saveTemplate, disabled: !canTemplate },
            ]} />
            <button type="button" className={`btn ghost${wants ? " on" : " icon"}`} aria-pressed={secOpen || wants} onClick={() => setSecOpen(!secOpen)} title="Sign or encrypt this message" aria-label={wants ? undefined : "Security"}>
              <Icon name={sec.encrypt ? "lock" : "shield"} size={16} />{wants && <> {[sec.sign && "Signed", sec.encrypt && "Encrypted"].filter(Boolean).join(" + ")}</>}
            </button>
            <Menu icon="more" iconOnly label="More" align="right" items={[
              { label: "Ask for a read receipt", checked: readReceipt, onClick: () => { setReadReceipt(!readReceipt); touch(); } },
            ]} />
          </div>
          <div className="row">
            <button type="button" className="btn ghost" title={`Save draft (${withMod("S")})`} onClick={saveNow}>Save draft</button>
            <button type="button" className="btn ghost icon danger" onClick={discard} title="Delete draft…" aria-label="Delete draft…"><Icon name="trash" size={16} /></button>
          </div>
        </div>
      </div>
    </div>
  );
}
