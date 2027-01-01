import { useEffect, useRef, useState } from "react";
import { closableTimer } from "./debounce.ts";
import type { AccountSummary, Identity } from "@brevduva/shared";
// the file itself, so the composer does not pull in the schema library with the rest of the package
import { mentionsAttachment } from "@brevduva/shared/src/attachmentHint.ts";
import { api, attachmentRef, htmlToPlain, parseRecipients, textToHtml, uploadFile, fmtSize, type UploadedFile } from "./api.ts";
import { RichEditor, sigBlock, type EditorHandle, type EditorValue } from "./RichEditor.tsx";
import { RecipientInput, addRecipient, useChipDragging } from "./RecipientInput.tsx";
import { EncryptSuggestion, useSecurityCaps } from "./encryptionHints.tsx";
import { unverifiedOf } from "./keyTrust.ts";
import { Icon } from "./icons.tsx";
import { IconButton, useDialog, useToast, type MenuItem } from "./ui.tsx";
import { settingsPath } from "./wording.ts";
import { hintFor } from "./commands.ts";
import { isMac, withHint } from "./shortcuts.ts";
import { ncField, ncOfAccount, useNc, type NcConn } from "./nc.ts";
import { timeMenu, whenLabel } from "./schedule.tsx";
import { NcFilePicker, PickTime } from "./modals.tsx";
import { Menu } from "./ui.tsx";
import { FOLLOW_UP_LABELS, FOLLOW_UP_NOTES, followUpDue, type FollowUpChoice } from "./followUps.ts";
import { getPref } from "./prefs.ts";
import type { ComposeInit, SecurityChoice } from "./composeInit.ts";
import { MESSAGE_PICTURES } from "./pictures.ts";
import { useSmartFeature } from "./smart.ts";
import { WritingPanel, writingMenu, type WriteAction } from "./WritingHelp.tsx";

export type { ComposeInit, SecurityChoice } from "./composeInit.ts";
import { fmtTime } from "./format.ts";
import { N_, serverText, t, tNode, useLang } from "./i18n.ts";
import { FloatWindow, useNarrow } from "./FloatWindow.tsx";
import { PhoneMenu, usePhone } from "./phone.tsx";
import { openWindow } from "./popout.ts";
import { signaturePlain } from "./htmlSignature.ts";
import { findPlainSignature, hasFormatting, htmlToPlainText, plainToHtml, plainWrittenEnd, replacePlainSignature, writtenPlain } from "./plainText.ts";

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
  return (d.body.textContent ?? "").split("---------- Forwarded message ----------")[0]!.split(t("---------- Forwarded message ----------"))[0]!;
};
const PNAME = { pgp: "PGP", smime: "S/MIME" } as const;
export interface SentInfo { outboxId?: string; delay: number; scheduledFor?: string; snapshot: ComposeInit }

interface Att { key: string; id?: string; filename: string; size: number; progress: number; error?: string; abort?: () => void }
let attSeq = 0;

/** An address's signature as HTML: the rich one, or the plain one turned into paragraphs. */
const signatureOf = (i?: Identity) => (i?.signatureHtml?.trim() ? i.signatureHtml : i?.signatureText?.trim() ? textToHtml(i.signatureText) : "");
/** The signature was entered as HTML and is kept as it is in the message (see htmlSignature.ts). */
const sigAsHtml = (i?: Identity) => !!(i?.signatureIsHtml && i.signatureHtml?.trim());
/** An address's signature as plain text: the text one, or the rich one's text. */
const plainSignatureOf = (i?: Identity) => (i?.signatureText?.trim() ? i.signatureText.trim() : i?.signatureHtml?.trim() ? signaturePlain(i.signatureHtml) : "");
/** Plain text without the signature (for a template). */
const withoutPlainSignature = (text: string, known: string) => {
  const f = findPlainSignature(text, known);
  return f ? text.slice(0, f.start) + text.slice(f.end) : text;
};
const refresh = (delay = 1500) => setTimeout(() => window.dispatchEvent(new Event("brevduva:refresh")), delay);
const addrs = (s: string) => parseRecipients(s).map((r) => r.raw);

export function Compose({ accounts, init, undoSeconds, onSent, onClose, onChanged, popOut = false, solo = false }: {
  accounts: AccountSummary[]; init: ComposeInit; undoSeconds: number; onSent: (s: SentInfo) => void; onClose: () => void; onChanged: () => void;
  /** offer "Open in a new window" */
  popOut?: boolean;
  /** the whole page is the composer (a window of its own, ComposeWindow.tsx) */
  solo?: boolean;
}) {
  // Every identity of every account is a possible sender; the account's default is preselected.
  const senders = accounts.flatMap((a) => a.identities.map((i) => ({ account: a, identity: i })));
  const initial =
    senders.find((s) => s.identity.id === init.identityId) ??
    senders.find((s) => s.account.id === (init.accountId ?? accounts[0]?.id) && s.identity.isDefault) ??
    senders[0];
  useLang();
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
  // a reply starts with an empty line to write on (replies.ts): what was typed already goes there
  const top = init.lead && baseHtml.startsWith("<p></p>") ? textToHtml(init.lead) : "<p></p>";
  const initialHtml = init.draftUid || init.signatureIn || !sig
    ? (baseHtml.startsWith("<p></p>") ? top + baseHtml.slice("<p></p>".length) : baseHtml)
    : baseHtml.startsWith("<p></p>")
      ? top + sigHtml + baseHtml.slice("<p></p>".length)
      : baseHtml + sigHtml;
  // Plain text or rich text: see ComposeInit.plain
  const [plain, setPlain] = useState(() => init.plain ?? (
    init.draftUid ? init.html === undefined
      : init.originalPlain !== undefined && getPref("replyInOriginalFormat") ? init.originalPlain
        : getPref("composeFormat") === "plain"));
  const plainRef = useRef<HTMLTextAreaElement>(null);
  // what each editor starts with when it appears (at the start, or after switching)
  const [richStart, setRichStart] = useState(initialHtml);
  const [plainStart, setPlainStart] = useState(() => {
    if (!plain) return "";
    if (init.html === undefined && (init.draftUid || init.signatureIn || init.plain)) return init.body ?? "";
    // the sender's plain signature where the rich one would be; a line to write on above a reply or forward
    const txt = htmlToPlainText(initialHtml, init.draftUid || init.signatureIn ? undefined : plainSignatureOf(initial?.identity) || undefined);
    return initialHtml.startsWith("<p></p>") ? `\n\n${txt}` : txt;
  });
  const switched = useRef(false);
  const warnedPlain = useRef(false);
  // The body is not React state: serialising the whole document on every keystroke (and redrawing the composer) made typing slow.
  // It is read from the editor when something needs it (flushBody), and at the latest a moment after typing stops.
  const body = useRef<EditorValue>(null!);
  body.current ??= plain ? { html: "", text: plainStart } : { html: initialHtml, text: init.html ? htmlToPlain(init.html) : init.body ?? "" };
  const templateable = (v: EditorValue) => (plainRef.current || (!v.html && v.text) ? !!withoutPlainSignature(v.text, plainSignatureOf(sender?.identity)).trim() : !!htmlToPlain(withoutSignature(v.html)).trim());
  const [canTemplate, setCanTemplate] = useState(() => templateable(body.current));
  const [atts, setAtts] = useState<Att[]>(() => (init.attachments ?? []).map((a) => ({ key: `a${++attSeq}`, id: a.id, filename: a.filename, size: a.size, progress: 1 })));
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [dragging, setDragging] = useState(false);
  const [status, setStatus] = useState(init.draftUid && !init.carried ? t("Editing saved draft") : "");
  const nc = useNc();
  const [picker, setPicker] = useState(false);
  const [pickSend, setPickSend] = useState(false);
  const [readReceipt, setReadReceipt] = useState(() => init.readReceipt ?? getPref("readReceipt"));
  const [followUp, setFollowUp] = useState<FollowUpChoice | null>(init.followUp ?? null);
  const [pickFollowUp, setPickFollowUp] = useState(false);
  // Save draft is quiet until something here differs from what was last saved with it
  const [changed, setChanged] = useState(init.carried?.edited ?? false);

  // ---- signing and encryption ----
  const memory = (id: string): SecurityChoice => { try { return JSON.parse(localStorage.getItem(`ncmail.sec.${id}`) ?? "null") ?? { sign: false, encrypt: false, protocol: "smime" }; } catch { return { sign: false, encrypt: false, protocol: "smime" }; } };
  const [sec, setSecState] = useState<SecurityChoice>(() => init.security ?? memory(initial?.identity.id ?? ""));
  const [secOpen, setSecOpen] = useState(!!(init.security?.sign || init.security?.encrypt));
  // the draft is saved again, so turning encryption on or off applies to the copy on the server too
  const setSec = (next: SecurityChoice) => { setSecState(next); localStorage.setItem(`ncmail.sec.${identityId}`, JSON.stringify(next)); if (next.encrypt !== sec.encrypt || next.protocol !== sec.protocol) touch(); };

  // ---- draft autosave: debounced, serialised, replaces the previous server copy ----
  const draftUid = useRef<number | undefined>(init.draftUid);
  const draftAccount = useRef<string | undefined>(init.draftUid ? initial?.account.id : undefined);
  const dirty = useRef(false);
  // the draft is saved 4 s after the last change; nothing is started once the composer has closed
  const [timer] = useState(() => closableTimer(4000));
  const chain = useRef<Promise<void>>(Promise.resolve());
  const latest = useRef({ identityId, to, cc, bcc, subject, text: body.current.text, html: body.current.html, plain, atts, sender, sec, readReceipt });
  latest.current = { identityId, to, cc, bcc, subject, text: body.current.text, html: body.current.html, plain, atts, sender, sec, readReceipt };
  /** Read the editor's text now, into `body` and `latest` (a new object: a kept version holds the old one). */
  const flushBody = () => {
    const v = plainRef.current ? { html: "", text: plainRef.current.value } : editorRef.current?.getValue();
    if (!v || (v.html === body.current.html && v.text === body.current.text)) return body.current;
    body.current = v; latest.current = { ...latest.current, html: v.html, text: v.text };
    return v;
  };
  const bodyTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const edit = () => { touch(); clearTimeout(bodyTimer.current); bodyTimer.current = setTimeout(() => setCanTemplate(templateable(flushBody())), 300); };
  useEffect(() => () => clearTimeout(bodyTimer.current), []);
  const attRefs = (list: Att[]) => list.filter((a) => a.id).map((a) => attachmentRef({ id: a.id!, filename: a.filename }));
  const hasContent = () => { flushBody(); const l = latest.current; return !!(l.to || l.cc || l.bcc || l.subject || l.text.trim() || l.atts.length || /<img\b/i.test(l.html)); };
  // Changed since it was opened or last saved with "Save draft": closing then asks what to do.
  const edited = useRef(init.carried?.edited ?? false);
  // The version the person chose to keep (a reopened draft, or the last "Save draft"); "Discard" on closing goes back to it.
  type Kept = { uid: number; account: string; l: typeof latest.current };
  const asking = useRef(false); // a question is open (closing or deleting): Esc and the buttons do not ask twice
  const kept = useRef<Kept | null>(init.draftUid && initial && (init.carried?.kept ?? true) ? { uid: init.draftUid, account: initial.account.id, l: latest.current } : null);
  const draftBody = (l: typeof latest.current, replacesUid?: number) => JSON.stringify({
    identityId: l.identityId, to: addrs(l.to), cc: addrs(l.cc), bcc: addrs(l.bcc), subject: l.subject, text: l.text,
    // plain text: no HTML part at all, so the draft reopens as plain text
    html: l.plain ? undefined : l.html,
    inReplyTo: init.inReplyTo, references: init.references ?? [], attachments: attRefs(l.atts), replacesUid, readReceipt: l.readReceipt,
    security: l.sec.encrypt ? { encrypt: true, protocol: l.sec.protocol } : undefined,
  });
  const postDraft = (l: typeof latest.current, replacesUid?: number) =>
    api<{ uid: number | null }>(`/accounts/${l.sender!.account.id}/drafts`, { method: "POST", body: draftBody(l, replacesUid) });

  const saveDraft = () => {
    chain.current = chain.current.then(async () => {
      flushBody();
      const l = latest.current;
      if (!dirty.current || !l.sender || !hasContent()) return;
      dirty.current = false;
      setStatus(t("Saving draft…"));
      try {
        const r = await postDraft(l, draftUid.current);
        draftUid.current = r.uid ?? undefined;
        draftAccount.current = l.sender.account.id;
        setStatus(t("Draft saved {time}", { time: fmtTime(new Date()) }));
        onChanged(); refresh();
      } catch (e: any) {
        dirty.current = true;
        setStatus(t("Draft not saved: {error}", { error: e.message }));
      }
    });
    return chain.current;
  };
  const touch = () => { dirty.current = true; edited.current = true; setChanged(true); timer.run(saveDraft); };
  useEffect(() => { timer.open(); return () => timer.close(); }, [timer]);

  // Address fields: a chip can be moved between them from its menu, or dragged (Cc and Bcc show up while a chip is dragged).
  const chipDragging = useChipDragging();
  const fields = [
    { label: N_("To"), value: to, set: setTo },
    { label: N_("Cc"), value: cc, set: setCc },
    { label: N_("Bcc"), value: bcc, set: setBcc },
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
    if (plainRef.current) {
      const prev = plainSignatureOf(sender?.identity);
      plainRef.current.value = replacePlainSignature(plainRef.current.value, prev, plainSignatureOf(next?.identity), !prev);
      flushBody();
    } else editorRef.current?.setSignature(signatureOf(next?.identity), !signatureOf(sender?.identity), sigAsHtml(next?.identity));
    setIdentityId(id); touch();
  };

  // "Save draft" in the footer: saves now and stays open; that version is the one kept if later changes are discarded
  const saveNow = async () => {
    timer.cancel();
    if (!hasContent()) { setStatus(t("Nothing to save yet")); return; }
    const l = latest.current;
    dirty.current = true; await saveDraft();
    if (!dirty.current && draftUid.current && draftAccount.current) { kept.current = { uid: draftUid.current, account: draftAccount.current, l }; edited.current = false; setChanged(false); }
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
        ? { title: t("Delete this draft?"), message: t("It is deleted from Drafts, with your changes. This cannot be undone."), confirmLabel: t("Delete draft"), danger: true }
        : { title: t("Delete this message?"), message: t("What you wrote is not kept."), confirmLabel: t("Delete"), danger: true }).finally(() => { asking.current = false; });
      if (!ok) return;
    }
    timer.cancel(); dirty.current = false; atts.forEach((a) => a.abort?.()); await deleteServerDraft(); onClose();
  };
  // Esc, the X or a click outside: asks whether to keep the changes; untouched messages just close.
  const close = async () => {
    if (asking.current) return;
    timer.cancel();
    const abortUploads = () => latest.current.atts.forEach((a) => !a.id && a.abort?.());
    if (!edited.current) { abortUploads(); onClose(); return; }
    if (!kept.current && !hasContent()) { dirty.current = false; abortUploads(); await deleteServerDraft(); onClose(); return; }
    asking.current = true;
    const choice = await dialog.choose({
      title: kept.current ? t("Save your changes to this draft?") : t("Save this draft?"),
      message: kept.current ? t("If you discard them, the draft stays as it was last saved.") : t("If you discard it, the message is deleted."),
      choices: [{ value: "save", label: t("Save draft") }, { value: "discard", label: kept.current ? t("Discard changes") : t("Discard") }],
    }).finally(() => { asking.current = false; });
    if (!choice) { if (dirty.current) timer.run(saveDraft); return; }
    abortUploads();
    if (choice === "save") {
      await saveDraft();
      if (dirty.current && hasContent()) return; // not saved: the error is shown and the message stays open
    } else {
      dirty.current = false;
      if (!kept.current) await deleteServerDraft();
      else try { await restoreKept(); } catch (e: any) { setStatus(t("Earlier version not restored: {error}", { error: e.message })); return; }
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
  // the Nextcloud of the account written from (Files opens there; another can be chosen when there are several)
  const ncConn = ncOfAccount(nc, sender?.account.id);
  const attachFromNc = async (paths: string[], from: NcConn | null) => {
    setPicker(false);
    try {
      const ups = await api<UploadedFile[]>("/nextcloud/files/attach", { method: "POST", body: JSON.stringify({ paths, ...ncField(from) }) });
      setAtts((cur) => [...cur, ...ups.map((u) => ({ key: `a${++attSeq}`, id: u.id, filename: u.filename, size: u.size, progress: 1 }))]); touch();
    } catch (e: any) { setErr(e.message); }
  };
  // "Send by mail" from Files: the files are fetched from Nextcloud as soon as the composer opens
  const ncStarted = useRef(false);
  useEffect(() => {
    if (ncStarted.current || !init.ncFiles?.length) return;
    ncStarted.current = true;
    attachFromNc(init.ncFiles, null);
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  // templates: reusable messages, inserted where the cursor is
  const [templates, setTemplates] = useState<Template[] | null>(null);
  const loadTemplates = () => api<Template[]>("/templates").then(setTemplates).catch(() => setTemplates([]));
  useEffect(() => { loadTemplates(); }, []);
  const applyTemplate = (tpl: Template) => {
    const ta = plainRef.current;
    if (ta) { ta.setRangeText(htmlToPlainText(tpl.html), ta.selectionStart, ta.selectionEnd, "end"); ta.focus(); flushBody(); }
    else editorRef.current?.insertHtml(tpl.html || "<p></p>");
    if (tpl.subject && !subject.trim()) setSubject(tpl.subject);
    touch();
  };
  const saveTemplate = async () => {
    const v = flushBody();
    const tpl = plainRef.current ? plainToHtml(withoutPlainSignature(v.text, plainSignatureOf(sender?.identity))) : withoutSignature(v.html);
    if (tpl.length > 200_000) { setErr(t("This message is too big to keep as a template. Pictures take a lot of room; remove them and try again.")); return; }
    const name = await dialog.prompt({ title: t("Save as a template"), label: t("Name"), initial: subject.trim() || t("Template"), confirmLabel: t("Save template") });
    if (!name) return;
    try {
      await api("/templates", { method: "POST", body: JSON.stringify({ name, subject, html: tpl }) });
      loadTemplates();
      toast({ kind: "success", message: t("Saved template “{name}”", { name }) });
    } catch (e: any) { setErr(e.message); }
  };
  // a file of the kept version stays uploaded, so that version can still be saved again
  const removeAtt = (a: Att) => { a.abort?.(); if (a.id && !kept.current?.l.atts.some((k) => k.id === a.id)) api(`/uploads/${a.id}`, { method: "DELETE" }).catch(() => {}); setAtts((cur) => cur.filter((x) => x.key !== a.key)); touch(); };
  const uploading = atts.some((a) => !a.id && !a.error);

  // ---- writing help (WritingHelp.tsx): works on the selection, or on what was written above the signature and quote ----
  const smartReady = useSmartFeature("smartWriting");
  type Target = { action: WriteAction; text: string; from: number; to: number; html: string };
  const [writing, setWriting] = useState<Target | null>(null);
  const startWriting = (action: WriteAction) => {
    const ta = plainRef.current;
    if (ta) {
      const sel = ta.selectionStart !== ta.selectionEnd;
      const from = sel ? ta.selectionStart : 0, to = sel ? ta.selectionEnd : plainWrittenEnd(ta.value);
      setWriting({ action, text: ta.value.slice(from, to), from, to, html: ta.value });
    } else {
      const w = editorRef.current?.written();
      if (!w) return;
      setWriting({ action, text: w.text, from: w.from, to: w.to, html: editorRef.current?.getValue()?.html ?? "" });
    }
  };
  const putWritten = (text: string) => {
    const w = writing!;
    const ta = plainRef.current;
    // the text it worked on was changed meanwhile: the answer goes where the cursor is instead
    if (ta) {
      if (ta.value === w.html) {
        // what was written keeps its blank lines before the signature or the quote
        const tail = ta.value.slice(w.from, w.to).match(/\n*$/)?.[0] ?? "";
        ta.setRangeText(text.trimEnd() + tail, w.from, w.to, "end");
      } else ta.setRangeText(text, ta.selectionStart, ta.selectionEnd, "end");
      ta.focus(); flushBody();
    } else {
      const ed = editorRef.current;
      // a blank line is kept between the text and the signature or quote below it
      if (ed && ed.getValue()?.html === w.html) ed.replaceRange(w.from, w.to, textToHtml(text) + (w.from === 0 ? "<p></p>" : ""));
      else ed?.insertHtml(textToHtml(text));
    }
    setWriting(null); touch();
  };

  const recipients = parseRecipients(`${to}, ${cc}, ${bcc}`);
  const allTo = recipients.filter((r) => r.valid).map((r) => r.address).join(",");
  const wants = sec.sign || sec.encrypt;
  const caps = useSecurityCaps(sender?.account.id, identityId, allTo, wants);
  const signOk = (p: "pgp" | "smime") => !!caps?.sign[p];
  const missing = (p: "pgp" | "smime") => (caps?.recipients ?? []).filter((r) => !r[p]).map((r) => r.email);
  const encOk = (p: "pgp" | "smime") => (caps?.recipients.length ?? 0) > 0 && missing(p).length === 0;
  const feasible = (p: "pgp" | "smime", c: SecurityChoice) => (!c.sign || signOk(p)) && (!c.encrypt || encOk(p));
  const secProblem = !wants || !caps ? null
    : sec.sign && !signOk(sec.protocol) ? t(sec.protocol === "pgp" ? "You have no {type} key for {address}. Add one under {where}, or switch the type." : "You have no {type} certificate for {address}. Add one under {where}, or switch the type.", { type: PNAME[sec.protocol], address: caps.from, where: settingsPath(sender?.account.name, t("Encryption")) })
    : sec.encrypt && !encOk(sec.protocol) ? (caps.recipients.length === 0 ? t("Add a recipient to encrypt.") : t(sec.protocol === "pgp" ? "No {type} key for {addresses}. Add theirs under {where}, or switch the type." : "No {type} certificate for {addresses}. Add theirs under {where}, or switch the type.", { type: PNAME[sec.protocol], addresses: missing(sec.protocol).join(", "), where: settingsPath(sender?.account.name, t("Encryption")) }))
    : null;
  const toggle = (what: "sign" | "encrypt") => {
    const next = { ...sec, [what]: !sec[what] };
    // pick the type that works, if only one does
    if ((next.sign || next.encrypt) && !feasible(next.protocol, next)) { const other = next.protocol === "pgp" ? "smime" : "pgp"; if (feasible(other, next)) next.protocol = other; }
    setSec(next);
  };

  // a reply or a forward nobody has written in yet is worth keeping too
  const draftToSave = changed || (!kept.current && !!(to || cc || bcc || subject || atts.length));
  const invalid = recipients.filter((r) => !r.valid);
  const canSend = !busy && !!sender && parseRecipients(to).length > 0 && !uploading && !secProblem;

  const send = async (force = false, sendAt?: Date) => {
    if (!canSend) return;
    if (invalid.length) { setErr(t("“{address}” is not a valid address. Fix or remove it before sending.", { address: invalid[0]!.raw })); return; }
    if (!force && !subject.trim()) {
      const ok = await dialog.confirm({ title: t("Send without a subject?"), message: t("This message has no subject."), confirmLabel: t("Send anyway"), cancelLabel: t("Go back") });
      if (!ok) return;
    }
    const { html, text } = flushBody();
    if (!atts.some((a) => a.id) && mentionsAttachment(plain ? writtenPlain(text) : writtenText(html))) {
      const ok = await dialog.confirm({ title: t("Send without an attachment?"), message: t("You mention an attachment, but nothing is attached."), confirmLabel: t("Send anyway"), cancelLabel: t("Go back") });
      if (!ok) return;
    }
    setBusy(true); setErr(""); timer.cancel();
    try {
      await chain.current; // let an in-flight draft save finish first so we know its UID
      const draft = draftAccount.current === sender!.account.id ? draftUid.current : undefined;
      const r = await api<{ queued?: boolean; outboxId?: string }>(`/accounts/${sender!.account.id}/send`, {
        method: "POST",
        body: JSON.stringify({
          identityId, to: addrs(to), cc: addrs(cc), bcc: addrs(bcc), subject, text, html: plain ? undefined : html,
          inReplyTo: init.inReplyTo, references: init.references ?? [], attachments: attRefs(atts), draftUid: draft, ...(sendAt ? { sendAt: sendAt.toISOString() } : { delaySeconds: undoSeconds }),
          security: wants ? sec : undefined, readReceipt,
          ...(followUp ? { followUpAt: followUpDue(followUp, sendAt).toISOString() } : {}),
        }),
      });
      dirty.current = false; onChanged(); refresh();
      onSent({
        outboxId: r.queued ? r.outboxId : undefined, delay: sendAt ? 0 : undoSeconds, scheduledFor: sendAt && +sendAt - Date.now() > 120_000 ? whenLabel(sendAt) : undefined,
        snapshot: { accountId: sender!.account.id, identityId, to, cc, bcc, subject, ...(plain ? { plain, body: text } : { html }), inReplyTo: init.inReplyTo, references: init.references,
          attachments: atts.filter((a) => a.id).map((a) => ({ id: a.id!, filename: a.filename, size: a.size, contentType: "" })), draftUid: draft, security: wants ? sec : undefined, readReceipt, followUp: followUp ?? undefined },
      });
      onClose();
    } catch (e: any) {
      setErr(e.message?.includes("Invalid input") || e.message?.includes(serverText("Invalid input")) ? t("Check the recipients: at least one valid address is required.") : e.message);
      // not sent: the draft is saved now, and the line beside the buttons says whether that worked
      if (hasContent()) { dirty.current = true; void saveDraft(); }
    }
    setBusy(false);
  };

  // ---- plain text or rich text, switched for this message ----
  const switchFormat = async (toPlain: boolean) => {
    if (toPlain === plain || asking.current) return;
    const cur = flushBody();
    const id = sender?.identity;
    if (toPlain) {
      // asked once per message, and only when something of what was written would be lost
      if (!warnedPlain.current && hasFormatting(withoutSignature(cur.html))) { // the signature has a plain version of its own
        asking.current = true;
        const ok = await dialog.confirm({ title: t("Write as plain text?"), message: t("Fonts, colours, links, lists and pictures in the text are taken out. The words stay, and quoted mail becomes lines starting with “>”."), confirmLabel: t("Use plain text") })
          .finally(() => { asking.current = false; });
        if (!ok) return;
      }
      warnedPlain.current = true;
      const txt = htmlToPlainText(cur.html, plainSignatureOf(id) || undefined);
      const text = cur.html.startsWith("<p></p>") ? `\n\n${txt}` : txt;
      body.current = { html: "", text };
      setPlainStart(text);
    } else {
      // the text kept as typed; the signature and quoted lines become a signature block and a quote again
      const known = plainSignatureOf(id);
      const f = findPlainSignature(cur.text, known);
      let html = plainToHtml(cur.text);
      if (f) {
        const sig = f.signature === known && signatureOf(id) ? sigBlock(signatureOf(id), sigAsHtml(id)) : sigBlock(plainToHtml(f.signature));
        const after = cur.text.slice(f.end);
        html = plainToHtml(cur.text.slice(0, f.start)) + sig + (after.trim() ? plainToHtml(after) : "");
      }
      body.current = { html, text: cur.text };
      setRichStart(html);
    }
    switched.current = true;
    latest.current = { ...latest.current, html: body.current.html, text: body.current.text, plain: toPlain };
    setPlain(toPlain);
    touch();
  };
  useEffect(() => {
    const ta = plainRef.current;
    if (!ta || !(switched.current || init.to)) return;
    ta.focus(); ta.setSelectionRange(0, 0); ta.scrollTop = 0;
  }, [plain]); // eslint-disable-line react-hooks/exhaustive-deps

  // ---- "Open in a new window": the draft is saved, and the window goes on with it (popout.ts) ----
  const narrow = useNarrow();
  const phone = usePhone();
  const popOutNow = async () => {
    if (busy || asking.current) return;
    if (atts.some((a) => !a.id)) { setErr(t("Wait until the attachments are uploaded, then open the message in a new window.")); return; }
    const r = document.querySelector(".compose-win")?.getBoundingClientRect();
    const win = openWindow({ w: Math.max(480, r?.width ?? 760), h: Math.max(360, r?.height ?? 640) });
    if (!win) { setErr(t("The browser did not open the window. Allow pop-ups for this site, or go on writing here.")); return; }
    timer.cancel(); setErr("");
    if (hasContent()) {
      dirty.current = true; await saveDraft();
      if (dirty.current) { win.cancel(); return; } // not saved: the error is shown, and the message stays here
    }
    const l = latest.current;
    const shown = win.show({
      accountId: draftAccount.current ?? l.sender?.account.id, identityId: l.identityId, to: l.to, cc: l.cc, bcc: l.bcc, subject: l.subject,
      ...(l.plain ? { plain: true, body: l.text } : { html: l.html }), signatureIn: true, inReplyTo: init.inReplyTo, references: init.references, note: init.note,
      attachments: l.atts.filter((a) => a.id).map((a) => ({ id: a.id!, filename: a.filename, size: a.size, contentType: "" })),
      draftUid: draftUid.current, security: l.sec, readReceipt: l.readReceipt, followUp: followUp ?? undefined,
      carried: { kept: !!kept.current, edited: edited.current },
    });
    if (!shown) { win.cancel(); setErr(t("The message could not be handed over to a new window. Go on writing here.")); return; }
    onClose();
  };

  // ---- a window of its own: its title is the subject, and closing it keeps what was written as a draft ----
  useEffect(() => { if (solo) document.title = subject.trim() || t("New message"); }, [solo, subject]);
  useEffect(() => {
    if (!solo) return;
    const unsaved = () => { flushBody(); return dirty.current && !!latest.current.sender && hasContent(); };
    // saved on the way out, as the autosave would have a moment later (a request that outlives the page; up to 64 KB)
    const save = () => {
      if (!unsaved()) return;
      const l = latest.current, body = draftBody(l, draftUid.current);
      if (body.length > 63_000) return;
      dirty.current = false;
      fetch(`/api/accounts/${l.sender!.account.id}/drafts`, { method: "POST", keepalive: true, headers: { "content-type": "application/json" }, body }).catch(() => {});
    };
    // too large to save on the way out: a browser asks first (the desktop app's windows do not ask)
    const ask = (e: BeforeUnloadEvent) => { if (!(window as any).brevduvaDesktop && unsaved() && draftBody(latest.current, draftUid.current).length > 63_000) e.preventDefault(); };
    window.addEventListener("pagehide", save);
    window.addEventListener("beforeunload", ask);
    return () => { window.removeEventListener("pagehide", save); window.removeEventListener("beforeunload", ask); };
  }, [solo]);

  // Ctrl/⌘+Enter (and ⇧⌘D on a Mac) sends, Ctrl/⌘+S saves the draft, Esc closes (asking about the draft when something changed).
  const keys = useRef<(e: KeyboardEvent) => void>(() => {});
  keys.current = (e) => {
    // the rest of the app stays usable while composing: its keys are its own, unless another dialog has them
    const target = e.target as Element | null;
    if (target && target !== document.body && !target.closest?.(".compose-win")) return;
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") { e.preventDefault(); send(); }
    // ⇧⌘D sends too on a Mac, as in Apple Mail
    else if (isMac && e.metaKey && e.shiftKey && !e.altKey && !e.ctrlKey && e.key.toLowerCase() === "d") { e.preventDefault(); send(); }
    // ⌘S / Ctrl+S saves the draft (instead of the browser saving the page)
    else if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") { e.preventDefault(); saveNow(); }
    // in Safari the editor marks every Esc as handled, though it does nothing with it
    else if (e.key === "Escape" && (!e.defaultPrevented || (e.target as Element | null)?.closest?.(".ProseMirror"))) close();
  };
  useEffect(() => { const h = (e: KeyboardEvent) => keys.current(e); window.addEventListener("keydown", h); return () => window.removeEventListener("keydown", h); }, []);

  const drops = {
    onDragOver: (e: React.DragEvent<HTMLElement>) => { if (e.dataTransfer.types.includes("Files")) { e.preventDefault(); setDragging(true); } },
    onDragLeave: (e: React.DragEvent<HTMLElement>) => { if (e.currentTarget === e.target || !e.currentTarget.contains(e.relatedTarget as Node)) setDragging(false); },
    onDrop: (e: React.DragEvent<HTMLElement>) => { if (e.dataTransfer.files.length && !e.defaultPrevented) { e.preventDefault(); attach(e.dataTransfer.files); } setDragging(false); },
  };
  const templateItems: MenuItem[] = [
    ...(templates ?? []).map((tpl) => ({ label: tpl.name, onClick: () => applyTemplate(tpl) })),
    ...(templates && templates.length === 0 ? [{ label: t("No templates yet"), disabled: true }] : []),
    { label: "", divider: true },
    { label: t("Save this message as a template…"), icon: "plus" as const, onClick: saveTemplate, disabled: !canTemplate },
  ];
  const remindItems: MenuItem[] = [
    { label: t("Off"), checked: !followUp, onClick: () => setFollowUp(null) },
    ...Object.keys(FOLLOW_UP_LABELS).map((k) => ({ label: t(FOLLOW_UP_LABELS[k]!), checked: followUp === k, onClick: () => setFollowUp(k) })),
    { label: "", divider: true },
    { label: followUp && !FOLLOW_UP_LABELS[followUp] ? t("Pick a date… ({date})", { date: whenLabel(new Date(followUp)) }) : t("Pick a date…"), icon: "calendar" as const, checked: !!followUp && !FOLLOW_UP_LABELS[followUp], onClick: () => setPickFollowUp(true) },
  ];
  const formItems: MenuItem[] = [
    { label: t("Plain text"), checked: plain, onClick: () => switchFormat(!plain) },
    { label: t("Ask for a read receipt"), checked: readReceipt, onClick: () => { setReadReceipt(!readReceipt); touch(); } },
  ];
  const pickFiles = () => fileInput.current?.click();
  const sendButton = (
    <div className="split-btn">
      <button className="btn primary" disabled={!canSend} onClick={() => send()} title={withHint(t("Send"), hintFor("send"))}>
        <Icon name="send" size={15} />{busy ? t("Sending…") : uploading ? t("Uploading…") : t("Send")}
      </button>
      <Menu icon="chevronDown" iconOnly variant="primary" label={t("Send later")} disabled={!canSend} items={timeMenu((d) => send(false, d), () => setPickSend(true))} />
    </div>
  );
  // on a phone the keyboard takes the bottom of the screen: attaching and sending are in the title bar, the rest under More
  const phoneMenu: MenuItem[] = [
    ...(nc.connections.length > 0 ? [{ label: t("Attach from Nextcloud…"), icon: "cloud" as const, onClick: () => setPicker(true) }] : []),
    { label: t("Templates"), icon: "file", filterable: true, children: templateItems },
    ...(smartReady ? [{ label: t("Writing help"), icon: "edit" as const, children: writingMenu(!!init.replyToId, startWriting) }] : []),
    { label: t("Sign or encrypt this message"), icon: "shield", checked: secOpen || wants, onClick: () => setSecOpen(!secOpen) },
    { label: t("Remind me if no reply"), icon: "bell", children: remindItems },
    { label: "", divider: true },
    ...formItems,
    { label: "", divider: true },
    { label: t("Save draft"), icon: "check", disabled: !draftToSave, onClick: saveNow },
    { label: t("Delete draft…"), icon: "trash", danger: true, onClick: discard },
  ];
  const content = (
    <>
        <input ref={fileInput} type="file" multiple hidden tabIndex={-1} onChange={(e) => { attach(e.target.files); e.target.value = ""; }} />
        {pickFollowUp && <PickTime title={t("Remind me if no reply by")} onPick={(d) => { setPickFollowUp(false); setFollowUp(d.toISOString()); }} onClose={() => setPickFollowUp(false)} />}
        {pickSend && <PickTime title={t("Send at")} onPick={(d) => { setPickSend(false); send(false, d); }} onClose={() => setPickSend(false)} />}
        {picker && <NcFilePicker mode="files" conn={ncConn} title={t("Attach from Nextcloud")} onPick={attachFromNc} onClose={() => setPicker(false)} />}
        {dragging && <div className="drop-overlay"><Icon name="upload" size={28} />{t("Drop files to attach, or drop pictures on the text to put them in it")}</div>}
        <div className="modal-head" data-tauri-drag-region={solo ? "deep" : undefined}>
          {phone && <IconButton icon="x" size={20} label={t("Close")} onClick={close} />}
          <b>{subject.trim() || t("New message")}</b>
          <span className="hint compose-status">{status}</span>
          {popOut && !solo && !narrow && <IconButton icon="popOut" label={t("Open in a new window")} onClick={popOutNow} disabled={busy} />}
          {phone ? <>
            <IconButton icon="paperclip" size={20} label={t("Attach files")} onClick={pickFiles} />
            <PhoneMenu items={phoneMenu} />
            {sendButton}
          </> : <IconButton icon="x" label={t("Close")} hint={hintFor("composeClose")} onClick={close} />}
        </div>
        <div className="modal-body">
          <div className="from-row">
            <span className="hint">{t("From")}</span>
            {senders.length > 1 ? (
              <select aria-label={t("From")} value={identityId} onChange={(e) => changeSender(e.target.value)}>
                {senders.map(({ account, identity }) => (
                  <option key={identity.id} value={identity.id}>
                    {identity.name} &lt;{identity.email}&gt;{accounts.length > 1 ? ` · ${account.name}` : ""}
                  </option>
                ))}
              </select>
            ) : <span>{sender ? `${sender.identity.name} <${sender.identity.email}>` : t("No sender address configured")}</span>}
            {sender?.identity.replyTo && <span className="hint compose-replyto" title={t("Set under {where}", { where: settingsPath(sender.account.name, t("Sender addresses")) })}>{t("Replies go to {address}", { address: sender.identity.replyTo })}</span>}
          </div>
          <div className="rcpt-row">
            <span className="hint">{t("To")}</span>
            <div className="rcpt-to">
              <div><RecipientInput {...fieldProps("To")} autoFocus={!init.to} /></div>
              {!showCc && !chipDragging && <button type="button" className="btn sm ghost" onClick={() => setShowCc(true)}>{t("Cc / Bcc")}</button>}
            </div>
          </div>
          {(showCc || chipDragging) && (
            <>
              <div className="rcpt-row"><span className="hint">{t("Cc")}</span><RecipientInput {...fieldProps("Cc")} /></div>
              <div className="rcpt-row"><span className="hint">{t("Bcc")}</span><RecipientInput {...fieldProps("Bcc")} /></div>
            </>
          )}
          <div className="rcpt-row"><span className="hint">{t("Subject")}</span><input aria-label={t("Subject")} value={subject} onChange={(e) => { setSubject(e.target.value); touch(); }} /></div>
          {plain ? (
            <div className="editor plain">
              <div className="plain-bar">
                <span className="hint">{tNode("{plain} · no fonts, colours or pictures", { plain: <b>{t("Plain text")}</b> })}</span>
                <button type="button" className="btn sm" onClick={() => switchFormat(false)}>{t("Use rich text")}</button>
              </div>
              <textarea ref={plainRef} className="plain-body" aria-label={t("Message")} defaultValue={plainStart} spellCheck onInput={edit} />
            </div>
          ) : (
            <RichEditor ref={editorRef} initialHtml={richStart} autofocus={init.to || switched.current ? "start" : false} pictures={MESSAGE_PICTURES} onError={setErr}
              onEdit={edit} />
          )}
          {atts.length > 0 && (
            <div className="att-list">
              {atts.map((a) => (
                <span className={`att${a.error ? " err" : ""}`} key={a.key} title={a.error ?? a.filename}>
                  <Icon name="paperclip" size={14} />
                  <span className="att-name"><bdi dir="ltr">{a.filename}</bdi></span>
                  <span className="hint">{a.error ? t("failed") : fmtSize(a.size)}</span>
                  <button type="button" className="btn icon sm ghost" aria-label={t("Remove {name}", { name: a.filename })} onClick={() => removeAtt(a)}><Icon name="x" size={13} /></button>
                  {!a.id && !a.error && <span className="att-bar" style={{ width: `${Math.round(a.progress * 100)}%` }} />}
                </span>
              ))}
            </div>
          )}
          <EncryptSuggestion caps={caps} encrypting={sec.encrypt} onEncrypt={(p) => { const next = { ...sec, encrypt: true, protocol: p }; setSec(feasible(p, next) ? next : { ...next, sign: false }); }} />
          {(secOpen || wants) && (
            <div className="sec-box">
              <div className="sec-opts">
                <label className="check-row"><input type="checkbox" checked={sec.sign} onChange={() => toggle("sign")} /><span><b>{t("Sign")}</b> <span className="hint">{t("proves it is from you")}</span></span></label>
                <label className="check-row"><input type="checkbox" checked={sec.encrypt} onChange={() => toggle("encrypt")} /><span><b>{t("Encrypt")}</b> <span className="hint">{t("only the recipients can read it")}</span></span></label>
                <div className="seg" role="group" aria-label={t("Type")} style={{ marginLeft: "auto" }}>
                  {(["smime", "pgp"] as const).map((p) => <button key={p} type="button" className={sec.protocol === p ? "on" : ""} onClick={() => setSec({ ...sec, protocol: p })} title={`${caps ? (signOk(p) ? t("You can sign with this") : t("No key of this type for your address")) : ""}`}>{PNAME[p]}</button>)}
                </div>
              </div>
              {secProblem && <div className="note warning">{secProblem}</div>}
              {wants && !secProblem && caps && (
                <div className="hint compose-note">
                  {sec.sign && <>{t("Signed as {address} ({type}).", { address: caps.from, type: PNAME[sec.protocol] })} </>}{sec.encrypt && <>{t("Encrypted for {addresses} and you.", { addresses: caps.recipients.map((r) => r.email).join(", ") })} {caps.drafts?.[sec.protocol] ? t("Drafts are saved encrypted to your own key.") : t("Drafts are saved on your mail server without encryption.")}</>}
                </div>
              )}
              {wants && !secProblem && caps && sec.encrypt && sec.protocol === "pgp" && unverifiedOf(caps.recipients).length > 0 && (
                <div className="note warning">{t("Unverified keys for {addresses}: they came with their mail, and nobody has confirmed they are theirs.", { addresses: unverifiedOf(caps.recipients).join(", ") })}</div>
              )}
            </div>
          )}
          {init.note && <div className="hint compose-note" role="status">{init.note}</div>}
          {followUp && (
            <div className="hint compose-note" role="status">
              <Icon name="bell" size={13} /> {FOLLOW_UP_NOTES[followUp]
                ? t(FOLLOW_UP_NOTES[followUp]!)
                : t("If nobody replies by {date}, the message comes back to your Inbox.", { date: whenLabel(new Date(followUp)) })}{" "}
              <button type="button" className="btn link" onClick={() => setFollowUp(null)}>{t("Don't remind me")}</button>
            </div>
          )}
          {readReceipt && <div className="hint compose-note">{t("A read receipt is requested. The recipient's mail program may ask them first, or not send one.")}</div>}
          {writing && <WritingPanel key={`${writing.action}:${writing.from}:${writing.to}`} action={writing.action} text={writing.text} replyToId={init.replyToId} onUse={putWritten} onClose={() => setWriting(null)} />}
          {err && <div className="note error">{err}</div>}
        </div>
        {!phone && <div className="modal-foot">
          <div className="row">
            {/* Send, with sending later on its arrow */}
            {sendButton}
            <span className="foot-sep" />
            {/* attaching | how the message is written and protected: icons, each named in its tooltip */}
            <button type="button" className="btn ghost icon" title={t("Attach files (or drop them here)")} aria-label={t("Attach files")} onClick={pickFiles}><Icon name="paperclip" size={16} /></button>
            {nc.connections.length > 0 && <button type="button" className="btn ghost icon" title={t("Attach from Nextcloud…")} aria-label={t("Attach from Nextcloud…")} onClick={() => setPicker(true)}><Icon name="cloud" size={16} /></button>}
            <Menu icon="file" iconOnly label={t("Templates")} title={t("Templates: insert one, or save this message as one")} filterable items={templateItems} />
            {smartReady && <Menu icon="edit" iconOnly label={t("Writing help")} title={t("Writing help, on this computer: draft a reply, rewrite or translate")} items={writingMenu(!!init.replyToId, startWriting)} />}
            <button type="button" className={`btn ghost${wants ? " on" : " icon"}`} aria-pressed={secOpen || wants} onClick={() => setSecOpen(!secOpen)} title={t("Sign or encrypt this message")} aria-label={wants ? undefined : t("Security")}>
              <Icon name={sec.encrypt ? "lock" : "shield"} size={16} />{wants && <> {[sec.sign && t("Signed"), sec.encrypt && t("Encrypted")].filter(Boolean).join(" + ")}</>}
            </button>
            <Menu icon="bell" iconOnly label={t("Remind me if no reply")} items={remindItems} />
            <Menu icon="more" iconOnly label={t("More")} align="right" items={formItems} />
          </div>
          <div className="row">
            <button type="button" className="btn ghost" disabled={!draftToSave} title={withHint(t("Save draft"), hintFor("saveDraft"))} onClick={saveNow}>{t("Save draft")}</button>
            <button type="button" className="btn ghost icon danger" onClick={discard} title={t("Delete draft…")} aria-label={t("Delete draft…")}><Icon name="trash" size={16} /></button>
          </div>
        </div>}
    </>
  );
  return solo
    // the whole window: in the desktop app on a Mac its header is where the window is dragged, beside the window buttons
    ? <main className="modal compose-win compose-solo" aria-label={t("New message")} {...drops}>{content}</main>
    // a window of its own in the app: it moves and resizes, and the rest of the app stays usable while it is open
    : <FloatWindow kind="compose" modal={false} width="min(760px, 100%)" label={t("New message")} className="modal compose-win" {...drops}>{content}</FloatWindow>;
}
