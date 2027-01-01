import { Fragment, memo, useEffect, useMemo, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { load as cload, peek, patchCached } from "./cache.ts";
import { replyInit, forwardInit, forwardAsAttachmentInit, replyToListInit, senderFor } from "./replies.ts";
import { allowImagesFrom, imagesAllowedFor, useReaderPrefs } from "./readerPrefs.ts";
import { useIntegrations, type ToKind } from "./integrations.ts";
import { api, can, folderPath, sortFolders, fmtAddr, fmtSize, type BulkAction, type Folder, type MessageFull, type MessageItem } from "./api.ts";
import { Avatar, Who } from "./ThreadBits.tsx";
import { isolated } from "./bidi.ts";
import { peopleInWords, threadPeople, threadTitle } from "./threadHeader.ts";
import { Icon, type IconName } from "./icons.tsx";
import { useHints } from "./commands.ts";
import { withHint } from "./shortcuts.ts";
import { PhoneActions } from "./phone.tsx";
import { IconButton, Menu, Skeleton, useDialog, useMedia, useToast, type MenuItem } from "./ui.tsx";
import { SecurityBanner } from "./SecurityBanner.tsx";
import { InviteBanner } from "./InviteBanner.tsx";
import { EventHint } from "./EventHint.tsx";
import { SignatureHint } from "./SignatureHint.tsx";
import { PhishingBanner } from "./PhishingBanner.tsx";
import { analyzeLinks } from "./linkCheck.ts";
import { isKnownContact, ncBaseUrls, ncField, ncOfAccount, setKnownContact, useNc, type NcConn } from "./nc.ts";
import { askPeople, personNow } from "./people.ts";
import { WithStatus } from "./PersonStatus.tsx";
import { useContextMenu } from "./ContextMenu.tsx";
import { timeMenu, whenLabel } from "./schedule.tsx";
import { cancelReminder, followUpMenu, followUpOf, remindMe, useFollowUps } from "./followUps.ts";
import { labelChip, useLabels } from "./labels.ts";
import { noLabelsYet, settingsPath } from "./wording.ts";
import { canPreview, mailCsp, printMessage } from "./mailDoc.ts";
import { recolor, themedCss, useLook, type Look } from "./messageLook.ts";
import { isTalkLink, messageInTalk, openTalk } from "./talk.ts";
import { AttachmentPreview, MakeFilter, NcFilePicker, PickTime, SourceModal, ToNextcloud } from "./modals.tsx";
import type { ComposeInit } from "./Compose.tsx";
import { fmtDateTime, fmtStamp } from "./format.ts";
import { usePref } from "./prefs.ts";
import { inThreadOrder } from "./mailList.ts";
import { unsubscribeFrom } from "./unsubscribe.ts";
import { canPopOut, openMessageWindow } from "./popout.ts";
import { isVip, useVips, vipMenuItem } from "./vips.tsx";
import { LONG_MESSAGE, SMART_THREAD, SmartPanel } from "./SmartPanel.tsx";
import { useSmartFeature, useSmartReady } from "./smart.ts";
import { TranslateView } from "./WritingHelp.tsx";
import { t, tn, tNode, useLang } from "./i18n.ts";

/** This page is one message in a window of its own (MessageWindow.tsx): no "Open in new window" in it. */
const soloMessage = new URLSearchParams(location.search).has("message");

const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));

/** The message body lives in a sandboxed iframe (no scripts) with a CSP that blocks remote loads until allowed. With a look
 *  it is shown in the theme's colours (messageLook.ts), without one as it was written, on white. */
function srcDoc(m: MessageFull, allowImages: boolean, html: string | null, look: Look | null) {
  const csp = mailCsp(allowImages);
  const body = html ?? `<pre style="white-space:pre-wrap;font:inherit;margin:0">${esc(m.text)}</pre>`;
  return `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><base target="_blank">
<style>html{color-scheme:light;background:#fff;color:#222;overflow-y:hidden;overflow-x:auto}body{font:14px/1.55 system-ui,-apple-system,"Segoe UI",sans-serif;margin:16px 24px;overflow-wrap:anywhere}img{max-width:100%;height:auto}blockquote{margin:0 0 0 .4em;padding-left:1em;border-left:3px solid #ddd;color:#555}a[data-ncmail-warn]{outline:2px solid #dc2626;outline-offset:2px;border-radius:2px;text-decoration:underline;cursor:not-allowed}a[data-ncmail-warn]::after{content:" [" attr(data-ncmail-link) "]";color:#dc2626;font-weight:600}${look ? themedCss(look) : ""}</style>${body}`;
}

/** Iframe that grows to its content. Same-origin is safe here: scripts are disabled by the sandbox and the CSP.
 *  The listeners put on its document below are a convenience only: macOS's web view runs none in a page without scripts.
 *  What must hold for a link is therefore in the document itself (linkCheck.ts takes the address off a suspect one). */
function AutoFrame({ doc, recolorWith, sheet, onCannotRecolor }: { doc: string; recolorWith?: Look; sheet?: boolean; onCannotRecolor?: () => void }) {
  const ref = useRef<HTMLIFrameElement>(null);
  const toast = useToast();
  const ro = useRef<ResizeObserver | null>(null);
  useEffect(() => () => ro.current?.disconnect(), []);
  const recent = useRef<{ h: number; at: number }[]>([]);
  const fit = () => {
    const el = ref.current, d = el?.contentDocument, w = el?.contentWindow;
    if (!el || !d || !w || !d.body) return;
    // The frame grows to the message and never scrolls by itself (html has overflow-y: hidden): a scrollbar of its own would
    // narrow the text, which then wraps taller, the frame grows, the scrollbar goes, the text wraps shorter... and the body
    // jumps up and down. The height counts what sticks out of the <html> box too (body.scrollHeight), plus room for a
    // horizontal scrollbar when the message is wider than the frame. (documentElement.scrollHeight would never go below the
    // frame's current height, so it cannot be used to shrink.)
    // A message wider than the frame (a newsletter made 640 px wide, say) is shrunk to fit, as mail apps do, down to 60%;
    // wider than that, it scrolls sideways. Measured at its own size, so the scale doesn't feed on itself.
    const zoom = parseFloat(d.body.style.zoom || "1");
    const natural = d.documentElement.scrollWidth / zoom, room = d.documentElement.clientWidth;
    const z = natural > room + 1 ? Math.max(0.6, Math.floor((room / natural) * 100) / 100) : 1;
    if (z !== zoom) d.body.style.zoom = z === 1 ? "" : String(z);
    const bs = w.getComputedStyle(d.body);
    const body = z === 1 ? d.body.scrollHeight + parseFloat(bs.marginTop) + parseFloat(bs.marginBottom)
      : d.body.getBoundingClientRect().height + (parseFloat(bs.marginTop) + parseFloat(bs.marginBottom)) * z;
    const content = Math.max(d.documentElement.getBoundingClientRect().height, body);
    const hScrollbar = Math.max(0, w.innerHeight - d.documentElement.clientHeight);
    let h = Math.max(40, Math.ceil(content + hScrollbar));
    // Should anything still flip between two heights, settle on the larger one instead of jumping.
    const now = Date.now();
    const r = recent.current.filter((x) => now - x.at < 1000);
    if (r.length >= 2 && r[r.length - 2]!.h === h && r[r.length - 1]!.h !== h) h = Math.max(h, r[r.length - 1]!.h);
    recent.current = [...r, { h, at: now }].slice(-6);
    if (el.style.height !== `${h}px`) el.style.height = `${h}px`;
  };
  return (
    <iframe ref={ref} title={t("Message")} className={`reader-frame${sheet ? " sheet" : ""}`} srcDoc={doc}
      sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
      onLoad={() => {
        const d = ref.current?.contentDocument;
        // a dark theme: the message's own colours, made for white paper, are turned around (or it is shown as written)
        if (d && recolorWith?.dark && !recolor(d, recolorWith)) onCannotRecolor?.();
        fit();
        ro.current?.disconnect();
        if (d && "ResizeObserver" in window) { ro.current = new ResizeObserver(fit); ro.current.observe(d.documentElement); }
        // keyboard shortcuts keep working while the message body has focus
        d?.addEventListener("click", (e) => {
          const link = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
          // a Talk conversation on the user's own Nextcloud (a meeting link in the mail): in the Talk app chosen in the desktop app, else Talk on the web
          if (link && isTalkLink(link.href, ncBaseUrls())) { e.preventDefault(); openTalk(link.href, toast); }
        });
        // the app's single-key shortcuts work from inside the message too; ⌘/Ctrl/Alt keys stay the browser's (⌘C copies, it does not write a message)
        d?.addEventListener("keydown", (e) => { if (!e.metaKey && !e.ctrlKey && !e.altKey) window.dispatchEvent(new KeyboardEvent("keydown", { key: e.key, shiftKey: e.shiftKey, bubbles: true })); });
      }} />
  );
}

type Patch = { seen?: boolean; flagged?: boolean; labels?: string[] };
interface Common {
  folders: Folder[]; accounts: AccountSummary[];
  onChanged: (id: string, patch: Patch) => void;
  /** A message in this folder was read (-1) or marked unread (+1) here: its unread count changes at once. */
  onUnseen?: (folderId: string, delta: number) => void;
  onRemoved: (id: string) => void;
  onCompose: (init: ComposeInit) => void;
  /** Move / copy / delete / spam by message id, with the list's undo toast. */
  act: (action: BulkAction, ids: string[], target?: Folder, extra?: Record<string, unknown>) => Promise<void>;
  onBack: () => void;
  /** The open conversation is muted; muting or unmuting it (with the list's undo toast). */
  muted?: boolean; mayMute?: boolean;
  onMute?: (muted: boolean) => Promise<void>;
}

const shortDate = (iso: string) => { const d = new Date(iso); return Number.isNaN(d.getTime()) ? "" : fmtStamp(d); };
const fullDate = (iso: string) => { const d = new Date(iso); return Number.isNaN(d.getTime()) ? "Invalid Date" : fmtDateTime(d); };

/** One message: collapsed summary row, or expanded with toolbar, body and attachments. */
/** Folders of mail you wrote or threw away: nothing in them proposes a meeting to you. */
const OWN_FOLDERS = new Set(["\\Sent", "\\Drafts", "\\Trash", "\\Junk"]);

function MessageView({ item, folder, expanded, onToggle, standalone, inThread, primary, smartAbove, ...c }: Common & {
  item: MessageItem; folder: Folder; expanded: boolean; onToggle?: () => void; standalone?: boolean; inThread?: boolean; primary?: boolean;
  /** The conversation has the smart features above it (SmartPanel), so a long message needs none of its own. */
  smartAbove?: boolean;
}) {
  const hint = useHints();
  const toast = useToast();
  const dialog = useDialog();
  const [unsubscribed, setUnsubscribed] = useState(false);
  const [toNc, setToNc] = useState<ToKind | null>(null);
  const [m, setM] = useState<MessageFull | null>(null);
  const [err, setErr] = useState("");
  const [allowImages, setAllowImages] = useState(false);
  const [seen, setSeen] = useState(item.seen);
  const [details, setDetails] = useState(false);
  const nc = useNc();
  const vips = useVips();
  // the Nextcloud of this message's account (none when it is set to none), and its other apps (Tasks, Calendar, Talk),
  // offered only when that Nextcloud has them
  const ncConn = ncOfAccount(nc, folder.accountId);
  const integrations = useIntegrations(!!ncConn, ncConn);
  const ctxMenu = useContextMenu();
  const [showSource, setShowSource] = useState(false);
  const smartReady = useSmartReady();
  const canTranslate = useSmartFeature("smartTranslate");
  const [translating, setTranslating] = useState(false);
  const [makeFilter, setMakeFilter] = useState(false);
  const { labels: allLabels } = useLabels(folder.accountId);
  const [pickSnooze, setPickSnooze] = useState(false);
  const [pickRemind, setPickRemind] = useState(false);
  const followUps = useFollowUps();
  const [preview, setPreview] = useState<number | null>(null);
  const [savePick, setSavePick] = useState<null | { idx: string; label: string }>(null);
  const toolbar = useRef<HTMLDivElement>(null);
  const [known, setKnown] = useState<boolean | null>(null);
  const prefs = useReaderPrefs();
  const [receiptDone, setReceiptDone] = useState(false);
  useEffect(() => { setUnsubscribed(false); setReceiptDone(false); }, [m?.id]);
  useEffect(() => { setKnown(null); if (expanded && m?.fromAddr && ncConn) isKnownContact(m.fromAddr).then(setKnown).catch(() => {}); }, [expanded, m?.id, !!ncConn]);
  useEffect(() => setSeen(item.seen), [item.seen]);
  // who in the header has an account on that Nextcloud, so their menus can offer Message in Talk at once
  useEffect(() => { if (expanded && m && ncConn && integrations?.talk) askPeople([m.fromAddr, ...m.to.map((a) => a.address), ...m.cc.map((a) => a.address)], ncConn); }, [expanded, m?.id, ncConn?.id, integrations?.talk]);

  useEffect(() => {
    if (!expanded) return;
    let live = true;
    // A message seen or hovered before is already cached (its content never changes), so it opens with no wait.
    const path = `/messages/${item.id}`;
    const cached = peek<MessageFull>(path);
    setM(cached ?? null); setErr(""); setAllowImages(false);
    (cached ? Promise.resolve(cached) : cload<MessageFull>(path)).then((x) => {
      if (!live) return;
      setM(x);
      if (!x.seen && can(folder, "s")) api(`/messages/${x.id}`, { method: "PATCH", body: JSON.stringify({ seen: true }) })
        .then(() => { setSeen(true); setM((v) => (v && v.id === x.id ? { ...v, seen: true } : v)); c.onChanged(x.id, { seen: true }); c.onUnseen?.(folder.id, -1); patchCached<MessageFull>(path, (v) => ({ ...v, seen: true })); }).catch(() => {});
    }).catch((e) => live && setErr(e.message));
    return () => { live = false; };
  }, [item.id, expanded]);

  const linkCheck = useMemo(() => (m?.html ? analyzeLinks(m.html) : { html: null as string | null, issues: [], notes: [] }), [m?.html]);
  // images load when allowed for this message, or for its sender when the message can be trusted with that (see imagesTrustable)
  const autoImages = !!m?.imagesTrustable && imagesAllowedFor(prefs.imageSenders, m.fromAddr);
  const showImages = (allowImages || autoImages) && !m?.remoteBlocked;
  // messages follow the theme; in a dark theme an HTML message can be shown as written instead (or is, when its colours
  // cannot be turned around well), on a white sheet
  const look = useLook();
  // phones: the toolbar keeps to one row; marking, starring, snoozing and reporting spam move into More
  const phone = useMedia("(max-width: 560px)");
  // and so does a narrow reading pane in a wide window: by the toolbar's own width, Reply and Move to drop their words
  // first (tight), then the rest moves into More as on a phone (narrow)
  const [barWidth, setBarWidth] = useState(Infinity);
  // the toolbar comes and goes with the message's state: watched whenever it is another element than before
  const watcher = useRef<{ el: Element | null; ro: ResizeObserver | null }>({ el: null, ro: null });
  useEffect(() => {
    const w = watcher.current, el = toolbar.current;
    if (el === w.el || typeof ResizeObserver === "undefined") return;
    w.ro?.disconnect();
    w.el = el;
    w.ro = el ? new ResizeObserver(([e]) => setBarWidth(e!.contentRect.width)) : null;
    if (el) w.ro!.observe(el);
  });
  useEffect(() => () => watcher.current.ro?.disconnect(), []);
  const narrow = phone || barWidth < 480;
  const tight = narrow || barWidth < 690;
  const [original, setOriginal] = useState(false);
  const [asWritten, setAsWritten] = useState(false);
  useEffect(() => { setOriginal(false); setAsWritten(false); }, [item.id]);
  const themed = !(look.dark && m?.html && (original || asWritten));
  const doc = useMemo(() => (m ? srcDoc(m, showImages, linkCheck.html, themed ? look : null) : ""), [m, showImages, linkCheck, themed, look]);
  // (sorted once per folder list, not on every render; above the early returns below, as hooks must be)
  const sameAcct = useMemo(() => (expanded ? sortFolders(c.folders.filter((f) => f.selectable && f.accountId === folder.accountId)) : []), [expanded, c.folders, folder.accountId]);

  // keyboard shortcuts r / a / l / f act on the message you are reading
  // (and u / Shift I / s mark and star it here, so this toolbar shows the change)
  const compose = useRef<Record<string, () => void>>({});
  useEffect(() => {
    if (!primary) return;
    const h = (e: Event) => {
      const name = (e as CustomEvent<string>).detail;
      compose.current[name]?.();
    };
    window.addEventListener("brevduva:cmd", h);
    return () => window.removeEventListener("brevduva:cmd", h);
  }, [primary]);

  if (!expanded) {
    return (
      <button className={`thread-card collapsed${inThread ? " in-thread" : ""}${seen ? "" : " unseen"}`} onClick={onToggle}>
        {inThread && <span className="gutter"><Avatar name={item.fromName} address={item.fromAddr} small /></span>}
        <span className="card-main collapsed-main">
          <span className="msg-from"><bdi>{item.fromName || item.fromAddr}</bdi></span>
          <span className="collapsed-text">{item.preview}</span>
          <span className="hint collapsed-date" title={fullDate(item.date)}>{item.hasAttachments && <Icon name="paperclip" size={13} />}{shortDate(item.date)}</span>
        </span>
      </button>
    );
  }
  if (err) return <div className="note error" style={{ margin: 12 }}>{err}</div>;
  if (!m) return <div className="reader-loading"><Skeleton label={t("Loading the message")} lines={4} /></div>;

  // Optimistic: the button reacts at once; if the server refuses, it goes back.
  const patch = async (p: Patch) => {
    const before = m;
    const delta = p.seen === undefined || p.seen === m.seen ? 0 : p.seen ? -1 : 1;
    setM({ ...m, ...p }); if (p.seen !== undefined) setSeen(p.seen); c.onChanged(m.id, p);
    if (delta) c.onUnseen?.(folder.id, delta);
    patchCached<MessageFull>(`/messages/${m.id}`, (v) => ({ ...v, ...p }));
    try { await api(`/messages/${m.id}`, { method: "PATCH", body: JSON.stringify(p) }); }
    catch (e: any) {
      setM(before); setSeen(before.seen); c.onChanged(m.id, { seen: before.seen, flagged: before.flagged });
      if (delta) c.onUnseen?.(folder.id, -delta);
      patchCached<MessageFull>(`/messages/${m.id}`, () => before);
      toast({ message: t("Could not update the message: {error}", { error: e.message }), kind: "error" });
    }
  };
  const saveToNc = async (folderPath: string, to: NcConn | null) => {
    const pick = savePick!; setSavePick(null);
    try { const r = await api<{ saved: string[] }>(`/messages/${m.id}/attachments/${pick.idx}/save-to-nextcloud`, { method: "POST", body: JSON.stringify({ folder: folderPath, ...ncField(to) }) }); toast({ kind: "success", message: t("Saved to Nextcloud: {files}", { files: r.saved.join(", ") }) }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const addContact = async () => {
    try { await api("/nextcloud/contacts", { method: "POST", body: JSON.stringify({ name: m.fromName, email: m.fromAddr, ...ncField(ncConn) }) }); setKnown(true); setKnownContact(m.fromAddr); toast({ kind: "success", message: t("Added {who} to your Nextcloud contacts", { who: m.fromName || m.fromAddr }) }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const isDraft = folder.specialUse === "\\Drafts";
  /** The right-click menu of a person in the header: the sender, or someone it went to. */
  const personMenu = (p: { name: string; address: string }, sender = false): MenuItem[] => {
    const who = p.name || p.address;
    const copy = (text: string) => { navigator.clipboard.writeText(text); toast({ message: t("Copied {text}", { text }) }); };
    const find = (q: string) => window.dispatchEvent(new CustomEvent("brevduva:search", { detail: q }));
    return [
      { label: t("Write to {who}", { who }), icon: "compose", onClick: () => c.onCompose({ accountId: folder.accountId, to: fmtAddr(p) }) },
      ...(ncConn && integrations?.talk && personNow(p.address, ncConn) ? [{ label: t("Message {who} in Talk", { who }), icon: "chat" as const, onClick: () => messageInTalk(p.address, ncConn, toast) }] : []),
      ...(sender && !isDraft ? [{ label: t("Reply"), icon: "reply" as const, hint: hint("reply"), onClick: () => reply(false) }] : []),
      { divider: true, label: "" },
      { label: t("Copy email address"), icon: "copy", onClick: () => copy(p.address) },
      ...(p.name ? [{ label: t("Copy name and address"), icon: "copy" as const, onClick: () => copy(fmtAddr(p)) }] : []),
      { divider: true, label: "" },
      { label: t("Find messages from {who}", { who }), icon: "search", onClick: () => find(`from:${p.address}`) },
      { label: t("Find messages to {who}", { who }), icon: "search", onClick: () => find(`to:${p.address}`) },
      ...(sender && ncConn && known === false ? [{ label: t("Add to contacts"), icon: "user" as const, onClick: addContact }] : []),
      vipMenuItem(vips, p, (message, error) => toast({ message, kind: error ? "error" : "success" })),
    ];
  };
  const people = (list: { name: string; address: string }[]) => list.map((a, i) => <Fragment key={i}>{i > 0 && ", "}<span className="person" onContextMenu={(e) => ctxMenu(e, personMenu(a))}><Who {...a} /></span></Fragment>);
  // in a folder someone shared with you, only what the server allows
  const mayRemove = can(folder, "te"), mayFlag = can(folder, "w"), maySeen = can(folder, "s");
  const archive = sameAcct.find((f) => f.specialUse === "\\Archive");
  const junk = sameAcct.find((f) => f.specialUse === "\\Junk");
  const inJunk = folder.specialUse === "\\Junk";
  const inTrash = folder.specialUse === "\\Trash";
  const run = async (action: BulkAction, target?: Folder) => { try { await c.act(action, [m.id], target); c.onRemoved(m.id); } catch { /* toast already shown */ } };
  // in Trash, deleting is for good: asked the same way as everywhere else
  const del = async () => {
    if (inTrash && !(await dialog.confirm({ title: t("Delete this message forever?"), message: t("This cannot be undone."), confirmLabel: t("Delete forever"), danger: true }))) return;
    run("delete");
  };
  const snoozeItems = timeMenu((d) => snooze(d), () => setPickSnooze(true));
  /** Snooze from the phone's More menu: the same choices as the toolbar's, opened under the toolbar. */
  const snoozeMenu = () => { const r = toolbar.current?.getBoundingClientRect(); ctxMenu({ clientX: (r?.right ?? window.innerWidth) - 220, clientY: r?.bottom ?? window.innerHeight, preventDefault() {} }, snoozeItems); };
  const toggleSeen = () => patch({ seen: !seen });
  const readItem = seen ? { label: t("Mark as unread"), icon: "mail" as const, hint: hint("unread") } : { label: t("Mark as read"), icon: "mailOpen" as const, hint: hint("read") };
  const snooze = async (d: Date) => { try { await c.act("snooze", [m.id], undefined, { until: d.toISOString() }); c.onRemoved(m.id); } catch { /* toast already shown */ } };
  const toggleLabel = async (slug: string) => {
    const has = (m.labels ?? []).includes(slug);
    try { await c.act(has ? "unlabel" : "label", [m.id], undefined, { label: slug }); const labels = has ? (m.labels ?? []).filter((x) => x !== slug) : [...(m.labels ?? []), slug]; setM({ ...m, labels }); c.onChanged(m.id, { labels }); patchCached<MessageFull>(`/messages/${m.id}`, (v) => ({ ...v, labels })); }
    catch { /* toast already shown */ }
  };
  // "Remind me if no reply" on a message you sent, or its reminder cancelled
  const reminder = followUpOf(m.id, followUps);
  const remind = async (d: Date) => {
    try { await remindMe(m.id, d); toast({ kind: "success", message: t("Reminder set for {when}. If nobody replies by then, the message comes back to your Inbox.", { when: whenLabel(d) }) }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const remindMenu = () => { const r = toolbar.current?.getBoundingClientRect(); ctxMenu({ clientX: (r?.right ?? window.innerWidth) - 220, clientY: r?.bottom ?? window.innerHeight, preventDefault() {} }, followUpMenu(remind, () => setPickRemind(true))); };
  const unremind = async () => {
    if (!reminder) return;
    try { await cancelReminder(reminder.id); toast({ message: t("Reminder cancelled"), action: { label: t("Undo"), run: () => { remind(new Date(reminder.due)); } } }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  const copyTo = async (target: Folder) => { try { await c.act("copy", [m.id], target); } catch { /* toast already shown */ } };
  const editDraft = async () => {
    const d = await api<any>(`/messages/${m.id}/draft`);
    c.onCompose({ accountId: d.accountId, identityId: d.identityId ?? undefined, to: d.to, cc: d.cc, bcc: d.bcc, subject: d.subject,
      body: d.text, html: d.html ?? undefined, inReplyTo: d.inReplyTo ?? undefined, references: d.references, attachments: d.attachments, draftUid: d.uid, security: d.security ?? undefined, readReceipt: !!d.readReceipt });
  };

  const unsubscribe = async () => { if (m.unsubscribe && (await unsubscribeFrom(m, dialog, toast)) && m.unsubscribe.method !== "link") setUnsubscribed(true); };
  const reply = (all: boolean) => c.onCompose(replyInit(m, c.accounts, folder.accountId, all, folder));
  const forward = () => c.onCompose(forwardInit(m, c.accounts, folder.accountId, folder));
  const replyList = () => m.listPost && c.onCompose(replyToListInit(m, c.accounts, folder.accountId, folder));
  const forwardAsAttachment = () => c.onCompose(forwardAsAttachmentInit([m], c.accounts, folder.accountId, m, folder));
  compose.current = { reply: () => !isDraft && reply(false), replyAll: () => !isDraft && reply(true), replyList: () => !isDraft && replyList(), forward: () => !isDraft && forward(),
    unread: () => maySeen && seen && patch({ seen: false }), read: () => maySeen && !seen && patch({ seen: true }), star: () => mayFlag && patch({ flagged: !m.flagged }) };

  const fromDomain = m.fromAddr.split("@")[1]?.toLowerCase() ?? "";
  const alwaysImages = async (sender: string) => {
    try { await allowImagesFrom(sender); setAllowImages(true); toast({ kind: "success", message: sender.startsWith("@") ? t("Images from everyone at {domain} will load automatically. You can change this in {place}.", { domain: sender.slice(1), place: settingsPath(t("Privacy")) }) : t("Images from {sender} will load automatically. You can change this in {place}.", { sender, place: settingsPath(t("Privacy")) }) }); }
    catch (e: any) { toast({ kind: "error", message: e.message }); }
  };
  // a read receipt is sent or declined once; either way it is not asked again
  const answerReceipt = async (send: boolean) => {
    try {
      await api(`/messages/${m.id}/receipt`, { method: "POST", body: JSON.stringify({ send }) });
      setReceiptDone(true);
      patchCached<MessageFull>(`/messages/${m.id}`, (v) => ({ ...v, receiptTo: null }));
      if (send) toast({ kind: "success", message: t("Read receipt sent to {address}", { address: m.receiptTo }) });
    } catch (e: any) { toast({ kind: "error", message: e.message }); }
  };

  /** What More holds, in the toolbar and in the phone's row of actions. */
  const more: MenuItem[] = [
    // phones: what the toolbar has no room for, in the same order (spam | read, star, snooze)
    ...(narrow ? [
      ...(junk && mayRemove ? [{ label: inJunk ? t("Not spam") : t("Report spam"), icon: "spam" as const, hint: hint("spam"), onClick: () => run(inJunk ? "notspam" : "spam") }, { label: "", divider: true }] : []),
      ...(maySeen ? [{ ...readItem, onClick: toggleSeen }] : []),
      ...(mayFlag ? [{ label: m.flagged ? t("Remove star") : t("Star"), icon: "star" as const, hint: hint("star"), onClick: () => patch({ flagged: !m.flagged }) }] : []),
      ...(mayRemove ? [{ label: t("Snooze"), icon: "clock" as const, hint: hint("snooze"), onClick: snoozeMenu }] : []),
      { label: "", divider: true },
    ] : []),
    ...(!isDraft ? [
      ...(m.listPost && narrow ? [{ label: t("Reply to list"), icon: "thread" as const, hint: hint("replyList"), onClick: replyList }] : []),
      { label: t("Forward as attachment"), icon: "forward" as const, onClick: forwardAsAttachment },
      { label: "", divider: true },
    ] : []),
    ...(!isDraft && c.onMute && c.mayMute && mayRemove ? [{ label: c.muted ? t("Unmute conversation") : t("Mute conversation"), icon: (c.muted ? "bell" : "bellOff") as IconName, hint: hint("mute"), onClick: () => { c.onMute!(!c.muted); } }] : []),
    ...(folder.specialUse === "\\Sent" ? [reminder
      ? { label: t("Cancel reminder"), icon: "bell" as const, detail: whenLabel(new Date(reminder.due)), onClick: unremind }
      : { label: t("Remind me if no reply…"), icon: "bell" as const, onClick: remindMenu }] : []),
    ...(!isDraft && ((c.onMute && c.mayMute && mayRemove) || folder.specialUse === "\\Sent") ? [{ label: "", divider: true }] : []),
    ...(integrations?.tasks ? [{ label: t("Create a task…"), icon: "check" as const, onClick: () => setToNc("task") }] : []),
    ...(integrations?.calendar ? [{ label: t("Create an event…"), icon: "calendar" as const, onClick: () => setToNc("event") }] : []),
    ...(integrations?.talk ? [{ label: t("Share to Talk…"), icon: "send" as const, onClick: () => setToNc("talk") }] : []),
    ...(integrations && (integrations.tasks || integrations.calendar || integrations.talk) ? [{ label: "", divider: true }] : []),
    ...(canPopOut && !soloMessage && !phone ? [{ label: t("Open in new window"), icon: "popOut" as const, onClick: () => { if (!openMessageWindow(m.id)) toast({ kind: "error", message: t("A new window could not be opened.") }); } }] : []),
    ...(canTranslate && m.text.trim() ? [{ label: t("Translate…"), icon: "thread" as const, onClick: () => setTranslating(true) }] : []),
    { label: t("Print"), icon: "file", onClick: () => printMessage(m, showImages) },
    ...(!isDraft ? [{ label: t("Make a filter from this message…"), icon: "filter" as const, onClick: () => setMakeFilter(true) }] : []),
    { label: t("View source and headers"), icon: "info", onClick: () => setShowSource(true) },
    { label: t("Download as .eml"), icon: "download", onClick: () => { window.location.href = `/api/messages/${m.id}/source?download=1`; } },
  ];
  const moveItems: MenuItem[] = sameAcct.filter((f) => f.id !== folder.id && can(f, "i")).map((f) => ({ label: folderPath(f), onClick: () => run("move", f) }));
  const copyItems: MenuItem[] = sameAcct.filter((f) => can(f, "i")).map((f) => ({ label: folderPath(f), onClick: () => copyTo(f) }));
  const labelChoices: MenuItem[] = allLabels.length ? allLabels.map((l) => ({ label: l.name, checked: (m.labels ?? []).includes(l.slug), onClick: () => toggleLabel(l.slug) })) : [{ label: noLabelsYet(c.accounts.find((a) => a.id === folder.accountId)), disabled: true, onClick: () => {} }];
  // on a phone the actions are at the bottom of the screen; another open message of the conversation keeps its own toolbar
  const atBottom = phone && primary;

  return (
    <article className={`thread-card${standalone ? " standalone" : ""}${inThread ? " in-thread" : ""}`}>
      {inThread && <div className="gutter">{ncConn ? <WithStatus email={m.fromAddr} conn={ncConn}><Avatar name={m.fromName} address={m.fromAddr} small /></WithStatus> : <Avatar name={m.fromName} address={m.fromAddr} small />}</div>}
      <div className="card-main">
        {atBottom && <PhoneActions more={[
            ...(!isDraft ? [{ label: t("Forward"), icon: "forward" as const, onClick: forward }] : []),
            ...(mayRemove ? [{ label: t("Move to"), icon: "move" as const, filterable: true, children: moveItems }] : []),
            { label: t("Copy to"), icon: "copy", filterable: true, children: copyItems },
            ...(mayFlag ? [{ label: t("Labels"), icon: "tag" as const, children: labelChoices }] : []),
            { label: "", divider: true }, ...more]}
          actions={[
            ...(isDraft ? [{ label: t("Edit draft"), icon: "edit" as const, onClick: editDraft }] : [
              { label: t("Reply"), icon: "reply" as const, onClick: () => reply(false) }, { label: t("Reply all"), icon: "replyAll" as const, onClick: () => reply(true) }]),
            mayRemove && archive && archive.id !== folder.id && { label: t("Archive"), icon: "archive", onClick: () => run("move", archive) },
            mayRemove && { label: t("Delete"), icon: "trash", danger: true, onClick: del },
          ]} />}
        {!atBottom && <div className="reader-toolbar" role="toolbar" aria-label={t("Message actions")} ref={toolbar}>
          <IconButton icon="chevronLeft" label={t("Back to the list")} className="back" onClick={c.onBack} />
          {isDraft ? <button className="btn sm primary" data-compose onClick={editDraft}><Icon name="edit" size={14} /> {t("Edit draft")}</button> : (
            <>
              {tight ? <IconButton icon="reply" label={t("Reply")} hint={hint("reply")} onClick={() => reply(false)} />
                : <button className="btn sm ghost" title={withHint(t("Reply"), hint("reply"))} onClick={() => reply(false)}><Icon name="reply" size={15} /> {t("Reply")}</button>}
              <IconButton icon="replyAll" label={t("Reply all")} hint={hint("replyAll")} onClick={() => reply(true)} />
              {m.listPost && <IconButton icon="thread" label={t("Reply to list ({address})", { address: m.listPost })} hint={hint("replyList")} onClick={replyList} />}
              <IconButton icon="forward" label={t("Forward")} hint={hint("forward")} onClick={forward} />
            </>
          )}
          {/* the same order as the selection toolbar and the right-click menu: remove | mark | file */}
          <span className="sep" />
          {mayRemove && archive && archive.id !== folder.id && <IconButton icon="archive" label={t("Archive")} hint={hint("archive")} onClick={() => run("move", archive)} />}
          {mayRemove && <IconButton icon="trash" label={inTrash ? t("Delete forever…") : t("Delete")} hint={hint("delete")} danger onClick={del} />}
          {!narrow && junk && mayRemove && <IconButton icon="spam" label={inJunk ? t("Not spam") : t("Report spam")} hint={hint("spam")} onClick={() => run(inJunk ? "notspam" : "spam")} />}
          {!narrow && <>
            <span className="sep" />
            {maySeen && <IconButton icon={readItem.icon} label={readItem.label} hint={readItem.hint} onClick={toggleSeen} />}
            {mayFlag && <IconButton icon="star" label={m.flagged ? t("Remove star") : t("Star")} hint={hint("star")} active={m.flagged} onClick={() => patch({ flagged: !m.flagged })} />}
            {mayRemove && <Menu icon="clock" iconOnly label={t("Snooze")} title={withHint(t("Snooze"), hint("snooze"))} items={snoozeItems} />}
          </>}
          <span className="sep" />
          {mayRemove && <Menu icon="move" label={t("Move to")} title={withHint(t("Move to"), hint("move"))} iconOnly={tight} filterable items={moveItems} />}
          {!narrow && <Menu icon="copy" iconOnly label={t("Copy to")} filterable items={copyItems} />}
          {mayFlag && <Menu icon="tag" iconOnly label={t("Labels")} items={labelChoices} />}
          <span style={{ flex: 1 }} />
          <Menu icon="more" iconOnly label={t("More")} align="right" items={more} />
        </div>}
        <div className="reader-head">
          {standalone && <h2>{m.subject || t("(no subject)")}</h2>}
          <div className="sender">
            {!inThread && (ncConn ? <WithStatus email={m.fromAddr} conn={ncConn}><Avatar name={m.fromName} address={m.fromAddr} /></WithStatus> : <Avatar name={m.fromName} address={m.fromAddr} />)}
            <div className="sender-main" onContextMenu={(e) => ctxMenu(e, personMenu({ name: m.fromName, address: m.fromAddr }, true))} onClick={onToggle} style={{ cursor: onToggle ? "pointer" : undefined }}>
              <div><span className="sender-name"><bdi>{m.fromName || m.fromAddr}</bdi></span>{isVip(vips, m.fromAddr) && <> <Icon name="star" size={12} filled className="star-on" title="VIP" /></>} <span className="sender-meta"><bdi dir="ltr">&lt;{m.fromAddr}&gt;</bdi></span></div>
              <div className="sender-meta">
                {fullDate(m.date)} · {tNode("to {people}", { people: m.to.slice(0, 2).map((a, i) => <Fragment key={i}>{i > 0 && ", "}<span className="person" onContextMenu={(e) => ctxMenu(e, personMenu(a))}><bdi>{a.name || a.address}</bdi></span></Fragment>) })}{m.to.length > 2 ? ` +${m.to.length - 2}` : ""}{m.cc.length ? " · " + t("cc {count}", { count: m.cc.length }) : ""}
                {" "}<button className="btn link" onClick={(e) => { e.stopPropagation(); setDetails(!details); }}>{details ? t("Hide details") : t("Details")}</button>
                {known === false && <>{" · "}<button className="btn link" onClick={(e) => { e.stopPropagation(); addContact(); }}>{t("Add to contacts")}</button></>}
                {m.unsubscribe && !unsubscribed && <>{" · "}<button className="btn link" onClick={(e) => { e.stopPropagation(); unsubscribe(); }}>{t("Unsubscribe")}</button></>}
              </div>
              {m.forwardedFrom && <ForwardedLine from={m.forwardedFrom} replyFrom={senderFor(m, c.accounts, folder.accountId, folder).identity?.email} />}
              {(m.labels ?? []).length > 0 && <div className="reader-labels">{(m.labels ?? []).map((slug) => { const l = allLabels.find((x) => x.slug === slug); return <span key={slug} {...labelChip(l)}>{l?.name ?? slug}</span>; })}</div>}
              {details && (
                <div className="sender-meta reader-details">
                  <div>{t("From:")} <Who name={m.fromName} address={m.fromAddr} /></div>
                  <div>{t("To:")} {people(m.to)}</div>
                  {m.cc.length > 0 && <div>{t("Cc:")} {people(m.cc)}</div>}
                  {m.auth?.present && <div>{t("Sender checks:")} SPF {m.auth.spf || t("n/a")} · DKIM {m.auth.dkim || t("n/a")} · DMARC {m.auth.dmarc || t("n/a")}</div>}
                  {m.replyTo.length > 0 && <div>{t("Reply-To:")} {people(m.replyTo)}</div>}
                </div>
              )}
            </div>
          </div>
        </div>
        <PhishingBanner key={`care-${m.id}`} warnings={m.warnings ?? []} links={linkCheck.issues} notes={linkCheck.notes} />
        <SecurityBanner message={m} accountId={folder.accountId} />
        {m.hasInvite && <InviteBanner messageId={m.id} from={m.fromAddr} />}
        {/* a meeting the message proposes (not an invitation, which has its own banner), in mail that came in */}
        {primary && smartReady && !m.hasInvite && !OWN_FOLDERS.has(folder.specialUse ?? "") && <EventHint key={m.id} messageId={m.id} />}
        {/* someone in your contacts with new details in their signature */}
        {primary && smartReady && !OWN_FOLDERS.has(folder.specialUse ?? "") && <SignatureHint key={`sig-${m.id}`} messageId={m.id} />}
        {translating && canTranslate && <TranslateView messageId={m.id} onHide={() => setTranslating(false)} />}
        {!smartAbove && m.text.length >= LONG_MESSAGE && <SmartPanel key={m.id} messageIds={[m.id]} accountId={folder.accountId} accounts={c.accounts} onCompose={c.onCompose} />}
        {m.remoteBlocked && <div className="note warning">{t("Remote images were removed: this encrypted message is not signed by the sender, so they are never loaded.")}</div>}
        {m.receiptTo && !receiptDone && prefs.readReceipts === "ask" && (
          <div className="note" role="group" aria-label={t("Read receipt")}>
            {t("{who} asked to be told when you read this.", { who: isolated(m.fromName || m.fromAddr) })}{" "}
            <button className="btn link" onClick={() => answerReceipt(true)}>{t("Send a read receipt")}</button>{" · "}
            <button className="btn link" onClick={() => answerReceipt(false)}>{t("Don't send")}</button>
          </div>
        )}
        {m.hasRemoteImages && !m.remoteBlocked && !showImages && (
          <div className="note warning">{t("Remote images are blocked to protect your privacy.")} <button className="btn link" onClick={() => setAllowImages(true)}>{t("Load images")}</button>
            {m.imagesTrustable && fromDomain && <>
              {" · "}<button className="btn link" onClick={() => alwaysImages(m.fromAddr.toLowerCase())}>{t("Always from {sender}", { sender: m.fromAddr })}</button>
              {" · "}<button className="btn link" onClick={() => alwaysImages(`@${fromDomain}`)}>{t("Always from everyone at {domain}", { domain: fromDomain })}</button>
            </>}
          </div>
        )}
        {look.dark && m.html && (
          <div className="look-bar">
            {asWritten
              ? <span className="hint">{t("Shown in its own colours: they can't be changed for the theme.")}</span>
              : <button className="btn sm ghost" onClick={() => setOriginal(!original)}><Icon name={original ? "check" : "file"} size={14} />{original ? t("Show in theme colours") : t("Show original")}</button>}
          </div>
        )}
        <AutoFrame key={themed ? "themed" : "original"} doc={doc} recolorWith={themed ? look : undefined} sheet={!themed} onCannotRecolor={() => setAsWritten(true)} />
        {pickRemind && <PickTime title={t("Remind me if no reply by")} onPick={(d) => { setPickRemind(false); remind(d); }} onClose={() => setPickRemind(false)} />}
        {pickSnooze && <PickTime title={t("Snooze until")} onPick={(d) => { setPickSnooze(false); snooze(d); }} onClose={() => setPickSnooze(false)} />}
        {showSource && <SourceModal messageId={m.id} onClose={() => setShowSource(false)} />}
        {makeFilter && <MakeFilter messageId={m.id} onClose={() => setMakeFilter(false)} />}
        {toNc && <ToNextcloud kind={toNc} message={m} conn={ncConn} onClose={() => setToNc(null)} onDone={(text, open) => { setToNc(null); toast({ kind: "success", message: text, ...(open ? { ttl: 10000, action: { label: t("Open chat"), run: () => openTalk(open, toast) } } : {}) }); }} />}
        {preview !== null && <AttachmentPreview messageId={m.id} items={m.attachments.filter((x) => canPreview(x.contentType))} start={preview} onClose={() => setPreview(null)} extra={!!ncConn ? (a) => <button className="btn sm ghost" onClick={() => { setPreview(null); setSavePick({ idx: String(a.idx), label: a.filename }); }}><Icon name="cloud" size={14} /> {t("Save to Nextcloud…")}</button> : undefined} />}
        {savePick && <NcFilePicker mode="folder" conn={ncConn} title={t("Save {name} to Nextcloud", { name: savePick.label })} onPick={(p, to) => saveToNc(p[0]!, to)} onClose={() => setSavePick(null)} />}
        {m.attachments.length > 0 && (
          <div className="attachments">
            {m.attachments.map((a) => (
              <span key={a.idx} className="att-chip" onContextMenu={(e) => ctxMenu(e, [
                ...(canPreview(a.contentType) ? [{ label: t("Preview"), icon: "search" as const, onClick: () => setPreview(m.attachments.filter((x) => canPreview(x.contentType)).findIndex((x) => x.idx === a.idx)) }] : []),
                { label: t("Download"), icon: "download", onClick: () => { window.location.href = `/api/messages/${m.id}/attachments/${a.idx}`; } },
                ...(ncConn ? [{ label: t("Save to Nextcloud…"), icon: "cloud" as const, onClick: () => setSavePick({ idx: String(a.idx), label: a.filename }) }] : []),
                { label: t("Copy file name"), icon: "copy", onClick: () => { navigator.clipboard.writeText(a.filename); toast({ message: t("Copied {text}", { text: a.filename }) }); } },
              ])}>
                {canPreview(a.contentType)
                  ? <a href={`/api/messages/${m.id}/attachments/${a.idx}`} title={t("Preview")} onClick={(e) => { e.preventDefault(); setPreview(m.attachments.filter((x) => canPreview(x.contentType)).findIndex((x) => x.idx === a.idx)); }}><Icon name="paperclip" size={14} /> <bdi dir="ltr">{a.filename}</bdi> <span className="hint">{fmtSize(a.size)}</span></a>
                  : <a href={`/api/messages/${m.id}/attachments/${a.idx}`}><Icon name="paperclip" size={14} /> <bdi dir="ltr">{a.filename}</bdi> <span className="hint">{fmtSize(a.size)}</span></a>}
                {!!ncConn && <IconButton icon="cloud" size={14} label={t("Save {name} to Nextcloud…", { name: a.filename })} onClick={() => setSavePick({ idx: String(a.idx), label: a.filename })} />}
              </span>
            ))}
            {!!ncConn && m.attachments.length > 1 && <button className="btn sm ghost" onClick={() => setSavePick({ idx: "all", label: t("all attachments") })}><Icon name="cloud" size={14} /> {t("Save all to Nextcloud…")}</button>}
          </div>
        )}
      </div>
    </article>
  );
}

/** A server passed this on to you from someone else's address (your other mailbox's forwarding rule, say): from where,
 *  and which of your addresses a reply goes out from, since it isn't the one the sender wrote to. */
function ForwardedLine({ from, replyFrom }: { from: string; replyFrom?: string }) {
  return (
    <div className="sender-meta forwarded-line">
      <Icon name="forward" size={12} /> {t("Forwarded to you from {address}", { address: from })}
      {replyFrom && replyFrom.toLowerCase() !== from.toLowerCase() && <> · {t("replies go from {address}", { address: replyFrom })}</>}
    </div>
  );
}

interface ThreadItem extends MessageItem { folderId: string; folderName: string }

/** The first unread message after one you had read (none when all are new, or none is): where "What's new" starts. */
export function firstNewOf(list: { id: string; seen: boolean }[]): string | null {
  const i = list.findIndex((m) => !m.seen);
  return i > 0 ? list[i]!.id : null;
}

/** A whole conversation, oldest first or newest first (Settings › Reading, or the button above it). Unread messages and
 *  the newest one start expanded. */
function ThreadView({ threadId, folder, onEmpty, ...c }: Common & { threadId: string; folder: Folder; onEmpty: () => void }) {
  const [items, setItems] = useState<ThreadItem[] | null>(null);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [err, setErr] = useState("");
  const seenIds = useRef(new Set<string>());
  // the first message that was new to you when the conversation was opened (with some read before it): "What's new"
  const [firstNew, setFirstNew] = useState<string | null>(null);
  const dialog = useDialog();
  const [order, setOrder] = usePref("threadOrder");

  const apply = (list: ThreadItem[], initial: boolean) => {
    if (!list.length) { onEmpty(); return; }
    if (initial) setFirstNew(firstNewOf(list));
    setItems(list);
    setOpen((cur) => {
      const next = new Set(initial ? [] : cur);
      list.forEach((m, i) => {
        const isNew = !seenIds.current.has(m.id);
        if (isNew && (!m.seen || i === list.length - 1) && (initial || !m.seen)) next.add(m.id);
        seenIds.current.add(m.id);
      });
      return next;
    });
  };
  // A conversation seen or hovered before shows instantly from the cache, then updates if anything changed.
  const load = (initial: boolean) => {
    const path = `/threads/${threadId}?folderId=${folder.id}&preview=1`;
    const cached = initial ? peek<ThreadItem[]>(path) : undefined;
    if (cached) apply(cached, true);
    return cload<ThreadItem[]>(path).then((list) => apply(list, initial && !cached)).catch((e) => setErr(e.message));
  };

  useEffect(() => { seenIds.current = new Set(); setItems(null); setErr(""); setFirstNew(null); load(true); }, [threadId]);
  useEffect(() => { // a new reply arriving while the conversation is open
    const h = () => load(false);
    window.addEventListener("brevduva:refresh", h);
    return () => window.removeEventListener("brevduva:refresh", h);
  }, [threadId, folder.id]);

  if (err) return <div className="reader-empty"><div className="note error">{err}</div></div>;
  if (!items) return <div className="reader-loading"><Skeleton label={t("Loading the conversation")} lines={4} /></div>;
  const last = items[items.length - 1]!;
  const { title, external } = threadTitle(last.subject);
  const people = threadPeople(items, c.accounts.flatMap((a) => [a.email, ...a.identities.map((i) => i.email)]));
  const allOpen = items.every((m) => open.has(m.id));
  const primaryId = [...items].reverse().find((m) => open.has(m.id))?.id;
  // Deleting the conversation: every message in it you may remove goes to Trash (your replies in Sent too). Opened from
  // Trash, it deletes forever, and only what is in Trash: a conversation never takes mail from Trash along otherwise.
  const folderOf = (m: ThreadItem) => c.folders.find((f) => f.id === m.folderId) ?? folder;
  const fromTrash = folder.specialUse === "\\Trash";
  const removable = items.filter((m) => can(folderOf(m), "te") && (folderOf(m).specialUse === "\\Trash") === fromTrash);
  const deleteAll = async () => {
    const ids = removable.map((m) => m.id);
    if (fromTrash && !(await dialog.confirm({ title: t("Delete this conversation forever?"), message: tn("Its message in Trash will be deleted. This cannot be undone.", "Its {count} messages in Trash will be deleted. This cannot be undone.", ids.length), confirmLabel: t("Delete forever"), danger: true }))) return;
    try { await c.act("delete", ids); } catch { return; /* toast already shown */ }
    ids.forEach((id) => c.onRemoved(id));
    const rest = items.filter((m) => !ids.includes(m.id));
    setItems(rest);
    if (!rest.length) onEmpty();
  };

  return (
    <div className="reader">
      <div className="thread-banner">
        <div className="thread-head">
          <div className="thread-about">
            <div className="thread-title">
              <h2 title={last.subject || undefined}>{title || t("(no subject)")}</h2>
              {external && <span className="chip warn" title={t("The subject is marked as mail from outside the organisation")}>{t("External")}</span>}
            </div>
            <div className="thread-meta">
              <span className="thread-faces">{people.slice(0, 4).map((p) => <Avatar key={p.address || p.name} name={p.name} address={p.address} small className="tiny" />)}</span>
              <span className="thread-names" title={people.map((p) => isolated(p.name)).join(", ")}>{peopleInWords(people)}</span>
              <span className="thread-count">{tn("{count} message", "{count} messages", items.length)}</span>
              <span className="thread-people">{tn("{count} person", "{count} people", people.length)}</span>
            </div>
          </div>
          <div className="thread-tools">
            <Menu align="right" icon="sort" label={order === "newest" ? t("Newest first") : t("Oldest first")}
              title={t("Change the order of the messages in conversations (also in Settings › Reading)")}
              items={[{ label: t("Newest first"), checked: order === "newest", onClick: () => setOrder("newest") }, { label: t("Oldest first"), checked: order !== "newest", onClick: () => setOrder("oldest") }]} />
            <IconButton icon={allOpen ? "collapseAll" : "expandAll"} label={allOpen ? t("Collapse all") : t("Expand all")} onClick={() => setOpen(allOpen ? new Set() : new Set(items.map((m) => m.id)))} />
            {removable.length > 0 && <>
              <span className="thread-sep" aria-hidden="true" />
              <IconButton icon="trash" className="thread-delete" label={fromTrash ? t("Delete conversation forever…") : t("Delete conversation")} onClick={deleteAll} />
            </>}
          </div>
        </div>
      </div>
      {items.length >= SMART_THREAD && <SmartPanel key={threadId} messageIds={items.map((m) => m.id)} newFrom={Math.max(0, items.findIndex((m) => m.id === firstNew))} accountId={folder.accountId} accounts={c.accounts} onCompose={c.onCompose} />}
      <div className="thread-list">
        {inThreadOrder(items, order).map((m) => (
          <MessageView key={m.id} item={m} inThread primary={m.id === primaryId} smartAbove={items.length >= SMART_THREAD} folder={c.folders.find((f) => f.id === m.folderId) ?? folder} {...c}
            expanded={open.has(m.id)}
            onToggle={() => setOpen((cur) => { const n = new Set(cur); n.has(m.id) ? n.delete(m.id) : n.add(m.id); return n; })}
            onRemoved={(id) => {
              const rest = items.filter((x) => x.id !== id);
              setItems(rest); c.onRemoved(id);
              if (!rest.length) onEmpty();
            }} />
        ))}
      </div>
    </div>
  );
}

/** Memo: MailView passes stable callbacks, so redrawing the list (selection, refreshes) leaves the open message alone. */
export const Reader = memo(ReaderImpl);
function ReaderImpl({ selection, folder, onEmpty, ...c }: Common & {
  selection: { messageId: string; threadId: string | null; item: MessageItem }; folder: Folder; onEmpty: () => void;
}) {
  usePref("dateStyle"); // dates follow the setting
  useLang(); // and the texts the language (a memo: the app re-rendering does not reach it)
  if (selection.threadId) return <ThreadView threadId={selection.threadId} folder={folder} onEmpty={onEmpty} {...c} />;
  return (
    <div className="reader">
      <MessageView key={selection.messageId} item={selection.item} folder={folder} expanded standalone primary {...c} />
    </div>
  );
}
