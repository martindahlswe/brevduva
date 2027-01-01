import { Resizer } from "./Resizer.tsx";
import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Icon, type IconName } from "./icons.tsx";
import { clearPersisted } from "./cache.ts";
import { AccountForm } from "./AccountForm.tsx";
import { IdentityEditor } from "./IdentityEditor.tsx";
import { IndexSettings } from "./IndexSettings.tsx";
import { AuthservSettings } from "./AuthservSettings.tsx";
import { SecuritySettings } from "./SecuritySettings.tsx";
import { AccountNextcloud, NextcloudSettings } from "./NextcloudSettings.tsx";
import { DavSettings } from "./DavSettings.tsx";
import { LabelSettings } from "./LabelSettings.tsx";
import { FilterSettings, type FilterDraft } from "./FilterSettings.tsx";
import { useNc } from "./nc.ts";
import { desktop } from "./embed.ts";
import { usePref } from "./prefs.ts";
import { useSplitInbox } from "./screener.ts";
import { LIST_LAYOUTS, LayoutIcon } from "./listLayout.tsx";
import { DEFAULT_COLS, SHOW_FIELDS, parseCols, parseShow, stringifyCols } from "./listColumns.ts";
import { THEMES, type ThemeOption } from "./themes.ts";
import { setReadReceipts, stopImagesFrom, useReaderPrefs } from "./readerPrefs.ts";
import { EmptyState, IconButton, useDialog } from "./ui.tsx";
import { usePhone } from "./phone.tsx";
import { Field, confirmDiscard, useRun, useSavedPref } from "./settingsKit.tsx";
import { N_, systemLang, t, tn, tNode, useLang } from "./i18n.ts";
import { QuickComposeSetting, ShortcutSettings } from "./ShortcutSettings.tsx";
import { searchSettings, placeLabel, type SearchEntry } from "./settingsSearch.ts";
import { APP_PAGE, PREFS, TABS, accountInitial, dateStyleExample, ncSubtitle, samePage, tabOf, type AccountTab, type PrefPage } from "./settingsPages.ts";
import { AppSettings, hasAppSettings } from "./AppSettings.tsx";
import { Notifications } from "./NotifySettings.tsx";
import { Keys } from "./Help.tsx";
import { SmartSettings } from "./SmartSettings.tsx";
import { useKeyMap } from "./commands.ts";

export type { AccountTab };
export type SettingsPage = { kind: PrefPage } | { kind: "nextcloud" } | { kind: "dav" } | { kind: "app" } | { kind: "add" } | { kind: "account"; id: string; tab: AccountTab; draft?: FilterDraft };

/** Templates: made from the composer ("Save this message as a template"), renamed or removed here. */
function Templates() {
  const dialog = useDialog();
  const [list, setList] = useState<{ id: string; name: string; subject: string }[] | null>(null);
  const { run, busy, note, setErr } = useRun();
  const load = () => api<{ id: string; name: string; subject: string }[]>("/templates").then(setList).catch((e) => setErr(e.message));
  useEffect(() => { load(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const rename = async (tpl: { id: string; name: string }) => {
    const name = await dialog.prompt({ title: t("Rename template"), label: t("Name"), initial: tpl.name, confirmLabel: t("Rename") });
    if (name && name !== tpl.name) await run(async () => { await api(`/templates/${tpl.id}`, { method: "PATCH", body: JSON.stringify({ name }) }); await load(); }, t("Template renamed"));
  };
  const remove = async (tpl: { id: string; name: string }) => {
    if (await dialog.confirm({ title: t("Remove the template “{name}”?", { name: tpl.name }), message: t("Messages you already sent with it are not changed."), confirmLabel: t("Remove"), danger: true }))
      await run(async () => { await api(`/templates/${tpl.id}`, { method: "DELETE" }); await load(); }, t("Template removed"));
  };
  return (
    <section className="card">
      <h3>{t("Templates")}</h3>
      <p className="hint">{tNode("Messages you send often. Insert one with {templates} in the composer, where you can also save the message you are writing as a new one.", { templates: <b>{t("Templates")}</b> })}</p>
      {list && list.length === 0 && <EmptyState small icon="file" title={t("No templates yet")} text={t("Write a message, then save it as a template from the composer.")} />}
      {list && list.length > 0 && (
        <div className="list">
          {list.map((tpl) => (
            <div key={tpl.id} className="list-row">
              <div className="list-row-main compact">
                <div className="list-row-title"><b>{tpl.name}</b>{tpl.subject && <span className="hint"> {tpl.subject}</span>}</div>
                <div className="row list-row-actions">
                  <button className="btn sm" disabled={busy} aria-label={t("Rename {name}…", { name: tpl.name })} onClick={() => rename(tpl)}>{t("Rename…")}</button>
                  <button className="btn sm danger" disabled={busy} aria-label={t("Remove {name}…", { name: tpl.name })} onClick={() => remove(tpl)}>{t("Remove…")}</button>
                </div>
              </div>
            </div>
          ))}
        </div>
      )}
      {note}
    </section>
  );
}

/** Read receipts: asked about in each message that requests one, or never sent. */
function ReadReceipts() {
  const { readReceipts } = useReaderPrefs();
  const { run, note } = useRun();
  if (!readReceipts) return null;
  return (
    <>
      <Field label={t("Read receipts")} hint={t("Some senders ask to be told when you have read their message. Brevduva never tells them without asking you first.")}>
        <select value={readReceipts} onChange={(e) => run(() => setReadReceipts(e.target.value as "ask" | "never"), t("Saved"))}>
          <option value="ask">{t("Ask each time")}</option>
          <option value="never">{t("Never send")}</option>
        </select>
      </Field>
      {note}
    </>
  );
}

/** Senders whose remote images load without asking ("Always from …" under a message), removable here. */
function ImageSenders() {
  const { imageSenders } = useReaderPrefs();
  const { run, busy, note } = useRun();
  if (!imageSenders) return null;
  return (
    <Field group label={t("Images that load automatically")} hint={t("Never in Junk, and never for a message that failed the sender checks.")}>
      {imageSenders.length === 0
        ? <EmptyState small icon="image" title={t("No senders yet")} text={tNode("Under a message with blocked images, choose {always} to load them for that sender every time.", { always: <b>{t("Always from …")}</b> })} />
        : (
          <div className="list">
            {imageSenders.map((s) => (
              <div key={s} className="list-row">
                <div className="list-row-main compact">
                  <div className="list-row-title">{s.startsWith("@") ? tNode("Everyone at {domain}", { domain: <b>{s.slice(1)}</b> }) : <b>{s}</b>}</div>
                  <div className="row list-row-actions">
                    <button className="btn sm" disabled={busy} aria-label={t("Remove {name}", { name: s.startsWith("@") ? s.slice(1) : s })} onClick={() => run(() => stopImagesFrom(s), t("Saved"))}>{t("Remove")}</button>
                  </div>
                </div>
              </div>
            ))}
          </div>
        )}
      {note}
    </Field>
  );
}

/** The split inbox: the Inbox as tabs by the kind of mail, with a Screener for first-time senders. */
function SplitInboxSetting() {
  const [split, setSplit] = useSplitInbox();
  const { run, busy, note } = useRun();
  return (
    <>
      <label className="check-row">
        <input type="checkbox" checked={split} disabled={busy} onChange={(e) => { const on = e.target.checked; run(() => setSplit(on), t("Saved")); }} />
        <span><b>{t("Split inbox: Important, Newsletters, Notifications, Screener")}</b>
          <span className="field-hint">{t("The Inbox shows tabs by the kind of mail. People writing to you for the first time wait in the Screener until you let them in. New-mail notifications and the unread count are only for Important mail.")}</span></span>
      </label>
      {note}
    </>
  );
}

function Reading() {
  const [threads, setThreads] = useSavedPref("threads");
  const [order, setOrder] = useSavedPref("threadOrder");
  return (
    <div className="stack">
      <section className="card">
        <h3>{t("Messages")}</h3>
        <label className="check-row">
          <input type="checkbox" checked={threads} onChange={(e) => setThreads(e.target.checked)} />
          <span><b>{t("Group messages into conversations")}</b><span className="field-hint">{t("Replies are shown together as one row. You can switch this from the list header too.")}</span></span>
        </label>
        <Field label={t("In an opened conversation")} hint={t("Where the newest message is when you open a conversation. You can switch this above a conversation too.")}>
          <select value={order} onChange={(e) => setOrder(e.target.value as "oldest" | "newest")}>
            <option value="oldest">{t("Oldest first, newest at the bottom")}</option>
            <option value="newest">{t("Newest first, at the top")}</option>
          </select>
        </Field>
        <SplitInboxSetting />
        <ReadReceipts />
      </section>
      <SmartFolderSettings />
    </div>
  );
}

function SmartFolderSettings() {
  const [starred, setStarred] = useSavedPref("smartStarred");
  const [unread, setUnread] = useSavedPref("smartUnread");
  return (
    <section className="card">
      <h3>{t("Smart folders")}</h3>
      <p className="hint">{t("Lists in the sidebar that gather mail from all your accounts and folders.")}</p>
      <label className="check-row">
        <input type="checkbox" checked={starred} onChange={(e) => setStarred(e.target.checked)} />
        <span><b>{t("Starred")}</b><span className="field-hint">{t("Every starred message, wherever it is filed (not in Junk or Trash).")}</span></span>
      </label>
      <label className="check-row">
        <input type="checkbox" checked={unread} onChange={(e) => setUnread(e.target.checked)} />
        <span><b>{t("Unread")}</b><span className="field-hint">{t("Every unread message, wherever it is filed (not in Junk, Trash, Sent or Drafts).")}</span></span>
      </label>
    </section>
  );
}

function Writing({ accounts, onPage }: { accounts: AccountSummary[]; onPage: (p: SettingsPage) => void }) {
  const [undoSend, setUndoSend] = useSavedPref("undoSend");
  const [readReceipt, setReadReceipt] = useSavedPref("readReceipt");
  const [format, setFormat] = useSavedPref("composeFormat");
  const [replyFormat, setReplyFormat] = useSavedPref("replyInOriginalFormat");
  return (
    <div className="stack">
      <section className="card">
        <h3>{t("Sending")}</h3>
        <Field label={t("Undo send")} hint={t("After you press Send the message waits this long, so you can still take it back. It is kept safely on the server, so quitting Brevduva does not lose it.")}>
          <select value={undoSend} onChange={(e) => setUndoSend(Number(e.target.value))}>
            <option value={0}>{t("Off: send immediately")}</option>
            {[5, 10, 20, 30].map((s) => <option key={s} value={s}>{tn("{count} second", "{count} seconds", s)}</option>)}
          </select>
        </Field>
        <label className="check-row">
          <input type="checkbox" checked={readReceipt} onChange={(e) => setReadReceipt(e.target.checked)} />
          <span><b>{t("Ask for a read receipt by default")}</b><span className="field-hint">{t("New messages ask the recipient's mail program to confirm when the message is opened. You can change it per message under More in the composer. Many people and programs never send one.")}</span></span>
        </label>
      </section>
      <section className="card">
        <h3>{t("Format")}</h3>
        <Field label={t("Write new messages as")} hint={t("Plain text has no fonts, colours or pictures in the text, and looks the same in every mail program. You can switch for each message under More in the composer.")}>
          <select value={format} onChange={(e) => setFormat(e.target.value as "rich" | "plain")}>
            <option value="rich">{t("Rich text")}</option>
            <option value="plain">{t("Plain text")}</option>
          </select>
        </Field>
        <label className="check-row">
          <input type="checkbox" checked={replyFormat} onChange={(e) => setReplyFormat(e.target.checked)} />
          <span><b>{t("Reply in the format of the original")}</b><span className="field-hint">{t("A reply to a plain-text message is written as plain text, and a reply to a rich one as rich text. When off, replies are written like new messages.")}</span></span>
        </label>
      </section>
      <Templates />
      {accounts.length > 0 && (
        <section className="card">
          <h3>{t("Signatures")}</h3>
          <p className="hint">{tNode("Each sender address has its own signature, set under the account's {senders}.", { senders: <b>{t("Sender addresses")}</b> })}</p>
          <div className="row">
            {accounts.map((a) => <button key={a.id} className="btn sm" onClick={() => onPage({ kind: "account", id: a.id, tab: "senders" })}>{t("{account}: Sender addresses", { account: a.name })}</button>)}
          </div>
        </section>
      )}
    </div>
  );
}

function Privacy() {
  const [remember, setRemember] = useSavedPref("persist");
  return (
    <div className="stack">
      <section className="card">
        <h3 className="same">{t("Privacy")}</h3>
        <label className="check-row">
          <input type="checkbox" checked={remember} onChange={(e) => {
            if (!e.target.checked) { clearPersisted(); localStorage.removeItem("ncmail.last"); }
            setRemember(e.target.checked);
          }} />
          <span><b>{t("Remember my last view so the app starts instantly")}</b>
            <span className="field-hint">{t("Keeps the senders and subjects of recently viewed lists on this computer. Turn it off on a shared computer; this also clears what was stored.")}</span></span>
        </label>
        <ImageSenders />
        <SpotlightSetting />
        <CrashReportsSetting />
      </section>
    </div>
  );
}

function LanguageField() {
  const [l, setL] = useSavedPref("lang");
  return (
    <Field label={t("Language")} hint={t("The app's menus, buttons and messages. Dates and times follow it too.")}>
      <select value={l} onChange={(e) => setL(e.target.value as typeof l)}>
        <option value="auto">{t("Automatic ({language})", { language: systemLang() === "sv" ? "Svenska" : "English" })}</option>
        <option value="en">English</option>
        <option value="sv">Svenska</option>
      </select>
    </Field>
  );
}

/** Mail in Spotlight (macOS only: elsewhere the core says it isn't available and nothing is shown). */
function SpotlightSetting() {
  const [state, setState] = useState<{ enabled: boolean; available: boolean } | null>(null);
  const { run, busy, note } = useRun();
  useEffect(() => { api<{ enabled: boolean; available: boolean }>("/desktop/spotlight").then(setState).catch(() => {}); }, []);
  if (!state?.available) return null;
  const change = (enabled: boolean) => run(async () => setState(await api("/desktop/spotlight", { method: "PATCH", body: JSON.stringify({ enabled }) })), t("Saved"));
  return (
    <>
      <label className="check-row">
        <input type="checkbox" checked={state.enabled} disabled={busy} onChange={(e) => change(e.target.checked)} />
        <span><b>{t("Show mail in Spotlight")}</b>
          <span className="field-hint">{t("Spotlight finds your messages by subject, sender and their first lines, and opens them here. Anyone using this computer account can search them. Turning it off removes your mail from Spotlight.")}</span></span>
      </label>
      {note}
    </>
  );
}

function CrashReportsSetting() {
  const [offer, setOffer] = useSavedPref("offerCrashReports");
  return (
    <label className="check-row">
      <input type="checkbox" checked={offer} onChange={(e) => setOffer(e.target.checked)} />
      <span><b>{t("Offer to report crashes")}</b>
        <span className="field-hint">{t("When Brevduva closed unexpectedly, show the report at the next start so you can read it and, if you want, report it on GitHub yourself. Reports stay on this computer; nothing is ever sent by itself.")}</span></span>
    </label>
  );
}

function DateStyleField() {
  const [style, setStyle] = useSavedPref("dateStyle");
  const sample = new Date(2026, 11, 7, 14, 30);
  const example = (v: "auto" | "24h" | "12h") => dateStyleExample(v, sample);
  return (
    <Field label={t("Dates and times")} hint={t("Used everywhere: the message list, the reader, the calendar and contacts.")}>
      <select value={style} onChange={(e) => setStyle(e.target.value as typeof style)}>
        <option value="auto">{t("As your system shows them ({example})", { example: example("auto") })}</option>
        <option value="24h">{t("24-hour clock, day first ({example})", { example: example("24h") })}</option>
        <option value="12h">{t("12-hour clock, month first ({example})", { example: example("12h") })}</option>
      </select>
    </Field>
  );
}

function MessageListSettings() {
  const [layout, setLayout] = useSavedPref("listLayout");
  const [pictures, setPictures] = useSavedPref("listPictures");
  const [groups, setGroups] = useSavedPref("listGroupDates");
  const [lines, setLines] = useSavedPref("listPreviewLines");
  const [pane, setPane] = useSavedPref("readingPane");
  const [colsRaw, setColsRaw] = useSavedPref("listColumns");
  const [showRaw, setShowRaw] = useSavedPref("listShow");
  const show = parseShow(showRaw);
  return (
    <section className="card">
      <h3>{t("Message list")}</h3>
      <Field group label={t("Layout")}>
        <div className="layout-pick">
          {LIST_LAYOUTS.map((l) => (
            <button key={l.id} className={layout === l.id ? "on" : ""} aria-pressed={layout === l.id}
              onClick={() => { setLayout(l.id); if (l.id === "table" && pane === "right") setPane("below"); }}>
              <LayoutIcon layout={l.id} /><b>{t(l.label)}</b><span className="field-hint">{t(l.hint)}</span>
            </button>
          ))}
        </div>
      </Field>
      {layout === "preview" && (
        <Field group label={t("Preview text")} hint={tNode("The first words of messages kept on this computer ({sync} in the account's settings). Signed and encrypted mail has none.", { sync: <b>{t("Sync and search")}</b> })}>
          <div className="seg w-auto">
            <button className={lines === 1 ? "on" : ""} aria-pressed={lines === 1} onClick={() => setLines(1)}>{tn("{count} line", "{count} lines", 1)}</button>
            <button className={lines === 2 ? "on" : ""} aria-pressed={lines === 2} onClick={() => setLines(2)}>{tn("{count} line", "{count} lines", 2)}</button>
          </div>
        </Field>
      )}
      {layout === "table" ? (
        <Field group label={t("Columns")} hint={t("Right-click the column headings, or choose View › Columns… above the list, to pick, order and size them.")}>
          <div><button className="btn sm" disabled={stringifyCols(parseCols(colsRaw)) === stringifyCols(DEFAULT_COLS)} onClick={() => setColsRaw("")}>{t("Reset columns")}</button></div>
        </Field>
      ) : (
        <Field group label={t("Show in list")} hint={t("Also in the list's View menu.")}>
          <div className="show-checks">
            {SHOW_FIELDS.map((f) => { const on = show[layout][f.id]; return (
              <label key={f.id}><input type="checkbox" checked={on} onChange={() => setShowRaw(JSON.stringify({ ...show, [layout]: { ...show[layout], [f.id]: !on } }))} />{t(f.label)}</label>
            ); })}
          </div>
        </Field>
      )}
      <Field group label={t("Reading pane")} hint={t("Off opens a message over the list; Back or Esc returns to it.")}>
        <div className="seg w-auto">
          {(["right", "below", "off"] as const).map((p) => <button key={p} className={pane === p ? "on" : ""} aria-pressed={pane === p} onClick={() => setPane(p)}>{p === "right" ? t("Right") : p === "below" ? t("Below") : t("Off")}</button>)}
        </div>
      </Field>
      <label className="check-row">
        <input type="checkbox" checked={pictures} disabled={layout === "compact" || layout === "table"} onChange={(e) => setPictures(e.target.checked)} />
        <span><b>{t("Sender pictures")}</b><span className="field-hint">{t("Contact photo, or initials on a colour. The Compact and Table layouts have none.")}</span></span>
      </label>
      <label className="check-row">
        <input type="checkbox" checked={groups} onChange={(e) => setGroups(e.target.checked)} />
        <span><b>{t("Group by date")}</b><span className="field-hint">{t("Headings for Today, Yesterday, earlier this week and so on, when the list is sorted by date.")}</span></span>
      </label>
    </section>
  );
}

function Look() {
  const [themeId] = usePref("theme");
  return (
    <div className="stack">
      <section className="card">
        <h3>{t("Theme")}</h3>
        <ThemePicker />
        <p className="hint">
          {themeId !== "auto"
            ? t("The theme is kept on this computer. Messages follow it too: in a dark theme, a message can still be shown in its own colours with Show original.")
            : t("Automatic: a built-in blue accent, light or dark as your system is set.")}
        </p>
      </section>
      <section className="card">
        <h3>{t("Language and dates")}</h3>
        <LanguageField />
        <DateStyleField />
      </section>
      <MessageListSettings />
    </div>
  );
}

/** Settings > Keyboard: the system-wide new-message shortcut first (desktop app), then every command's shortcut. */
function Keyboard() {
  const keys = useKeyMap();
  return (
    <div className="stack">
      {desktop?.quickCompose && <QuickComposeSetting />}
      <section className="card">
        <h3>{t("Shortcuts in Brevduva")}</h3>
        <p className="hint">{tNode("{palette} opens the command palette: type what you want to do, a folder, a label or a person. {help} lists every shortcut. Change one by clicking Change and pressing the new keys; for a sequence, press them one after the other.", { palette: <Keys list={keys.palette ?? []} />, help: <Keys list={keys.help ?? []} /> })}</p>
        <ShortcutSettings />
      </section>
    </div>
  );
}

function RemoveAccount({ account, onRemoved }: { account: AccountSummary; onRemoved: () => void }) {
  const dialog = useDialog();
  const { run, busy, note } = useRun();
  const remove = async () => {
    if (!(await dialog.confirm({
      title: t("Remove “{name}”?", { name: account.name }),
      message: t("Its sender addresses and its local mail index are removed from this app. Mail on the server is not touched, and you can add the account again."),
      confirmLabel: t("Remove account"), danger: true,
    }))) return;
    if (await run(() => api(`/accounts/${account.id}`, { method: "DELETE" }), t("Removed {name}", { name: account.name }))) onRemoved();
  };
  return (
    <section className="card">
      <div className="set-row">
        <div><h3>{t("Remove account")}</h3><span className="field-hint">{t("Removes it, its sender addresses and its mail index from Brevduva. Mail on the server is not touched.")}</span></div>
        <button className="btn danger" disabled={busy} onClick={remove}>{busy ? t("Removing…") : t("Remove account…")}</button>
      </div>
      {note}
    </section>
  );
}

export function Settings({ accounts, page, onPage: setPage, onChanged, onAdded, onRemoved: removed, accountsLoad, startAtList = false, onClose }: {
  /** On a phone: open on the list of pages (when no page in particular was asked for), and what the list's back button does. */
  startAtList?: boolean; onClose?: () => void;
  accounts: AccountSummary[]; page: SettingsPage; onPage: (p: SettingsPage) => void;
  onChanged: () => void; onAdded: (a: AccountSummary) => void; onRemoved: () => void;
  /** While the accounts are still coming, or didn't come (the Settings window): the app's own pages work meanwhile. */
  accountsLoad?: { loading: boolean; error: string; retry: () => void };
}) {
  const ncState = useNc();
  const dialog = useDialog();
  useLang();
  // another page: unsaved edits on this one are asked about first
  const onPage = async (p: SettingsPage) => {
    if (!samePage(p, page)) { if (!(await confirmDiscard(dialog))) return false; setPage(p); }
    setListAt(null);
    return true;
  };
  // ---- a phone shows one thing at a time: the list of pages, an account's pages, or a page ----
  // (the list is shown over the page it was opened from: another page asked for, from anywhere, is shown at once)
  const phone = usePhone();
  const pageKey = (p: SettingsPage) => JSON.stringify(p);
  const [listAt, setListAt] = useState<string | null>(startAtList ? pageKey(page) : null);
  const [listOf, setListOf] = useState<string | null>(null); // the account whose pages are listed
  const [finding, setFinding] = useState(false);
  const atList = phone && listAt === pageKey(page);
  const back = async () => {
    if (!atList) { if (!(await confirmDiscard(dialog))) return; setListOf(page.kind === "account" ? page.id : null); setListAt(pageKey(page)); }
    else if (finding) { setFinding(false); setQuery(""); }
    else if (listOf) setListOf(null);
    else onClose?.();
  };
  const onRemoved = () => { setListOf(null); setListAt(pageKey({ kind: "reading" })); removed(); };
  // searching: the cards found stand in for the menu; choosing one opens its page and points at it
  const [query, setQuery] = useState("");
  const [mark, setMark] = useState<{ card: string; at: number } | null>(null);
  const found = query.trim() ? searchSettings(query, { accounts: accounts.length > 0, app: phone && hasAppSettings() }) : null;
  const goTo = async (e: SearchEntry) => {
    const id = page.kind === "account" && accounts.some((a) => a.id === page.id) ? page.id : accounts[0]?.id;
    const to: SettingsPage = e.at.kind === "account" ? { kind: "account", id: id!, tab: e.at.tab } : { kind: e.at.kind };
    if (await onPage(to)) setMark({ card: t(e.card), at: Date.now() });
  };
  const panelRef = useRef<HTMLElement>(null);
  useFoundCard(panelRef, mark);
  const account = page.kind === "account" ? accounts.find((a) => a.id === page.id) : undefined;
  const nav = (active: boolean, onClick: () => void, label: React.ReactNode, sub?: string, open = false) => (
    <button className={`snav-item${active ? " active" : ""}${open ? " open" : ""}`} aria-current={active ? "page" : undefined} onClick={onClick}>
      <span className="snav-label">{label}</span>{sub && <span className="snav-sub">{sub}</span>}
    </button>
  );
  // a section of the menu: its heading stands out (an icon, the text's own colour), its pages sit under it on a guide line
  const group = (icon: IconName, label: string, items: React.ReactNode) => (
    <div className="snav-section">
      <div className="snav-group"><Icon name={icon} size={15} />{label}</div>
      <div className="snav-items">{items}</div>
    </div>
  );

  const pref = PREFS.find((p) => p.id === page.kind);
  let title = "", blurb = "", panel: React.ReactNode = null;
  if (pref) {
    title = t(pref.label); blurb = t(pref.blurb);
    panel = pref.id === "reading" ? <Reading /> : pref.id === "writing" ? <Writing accounts={accounts} onPage={onPage} />
      : pref.id === "notifications" ? <div className="stack"><Notifications accounts={accounts} /></div> : pref.id === "privacy" ? <Privacy />
      : pref.id === "keyboard" ? <Keyboard /> : pref.id === "smart" ? <div className="stack"><SmartSettings /></div> : <Look />;
  }
  if (page.kind === "nextcloud") { title = "Nextcloud"; blurb = t("Your connection to Nextcloud, and what Brevduva uses it for."); panel = <NextcloudSettings accounts={accounts} onCalendars={() => onPage({ kind: "dav" })} talk={desktop?.talkApps ? <TalkAppSetting /> : null} />; }
  if (page.kind === "dav") { title = t("Calendars and contacts"); blurb = t("Calendars for the calendar and for invitations, and address books for recipient suggestions: your Nextcloud's, or any CalDAV and CardDAV server's."); panel = <DavSettings accounts={accounts} />; }
  if (page.kind === "app") { title = t(APP_PAGE.label); blurb = t(APP_PAGE.blurb); panel = <AppSettings />; }
  if (page.kind === "add") {
    title = t("Add an account"); blurb = t("Connect a mail account with its address and password: the servers are found for you. Passwords are stored encrypted.");
    panel = <AccountForm mode="add" onDone={onAdded} onCancel={accounts.length ? () => (phone ? back() : onPage({ kind: "reading" })) : undefined} />;
  } else if (page.kind === "account" && account) {
    const tab = tabOf(page.tab);
    title = t(tab.label); blurb = t(tab.blurb);
    panel = tab.id === "account" ? (
      <div className="stack">
        {/* one form for the name, the address and the servers: one bar to save or discard them */}
        <AccountForm key={`e-${account.id}`} mode="edit" account={account} onDone={() => onChanged()} />
        <AccountNextcloud key={`n-${account.id}`} account={account} />
        <AuthservSettings key={`a-${account.id}`} account={account} />
        <RemoveAccount account={account} onRemoved={onRemoved} />
      </div>
    ) : tab.id === "senders" ? <IdentityEditor key={account.id} account={account} onChanged={onChanged} />
      : tab.id === "filters" ? <FilterSettings key={account.id} account={account} draft={page.draft} />
      : tab.id === "labels" ? <LabelSettings key={account.id} account={account} />
      : tab.id === "encryption" ? <SecuritySettings key={account.id} account={account} />
      : <IndexSettings key={account.id} account={account} onChanged={onChanged} />;
  }

  // the accounts aren't there (yet): said in the menu, and on an account's page instead of its settings
  const accountsNote = accountsLoad?.error ? (
    <div className="note error" role="alert">
      {t("Couldn't load your accounts: {error}", { error: accountsLoad.error })}{" "}
      <button type="button" className="btn sm" onClick={accountsLoad.retry}>{t("Try again")}</button>
    </div>
  ) : accountsLoad?.loading ? <p className="hint" role="status">{t("Loading accounts…")}</p> : null;
  if (page.kind === "account" && !account && accountsNote) { title = t("Accounts"); blurb = ""; panel = accountsNote; }

  const ncSub = ncSubtitle(ncState);
  const listed = accounts.find((a) => a.id === listOf);
  return (
    <div className={`settings${phone ? (atList ? " at-list" : " at-page") : ""}`}>
      {phone && <header className="header phone-head">
        <IconButton icon="chevronLeft" size={20} label={t("Back")} onClick={back} />
        {atList && finding ? (
          <input type="search" autoFocus value={query} placeholder={t("Search settings")} aria-label={t("Search settings")} spellCheck={false} onChange={(e) => setQuery(e.target.value)} />
        ) : <h1 className="phone-title">{!atList ? title : listed ? listed.name : t("Settings")}</h1>}
        {atList && !finding && <IconButton icon="search" size={20} label={t("Search settings")} onClick={() => setFinding(true)} />}
      </header>}
      <nav className="settings-nav" aria-label={t("Settings")}>
        <h2>{t("Settings")}</h2>
        <div className="snav-search">
          <Icon name="search" size={14} />
          <input type="search" value={query} placeholder={t("Search settings")} aria-label={t("Search settings")} spellCheck={false}
            onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape" && query) { e.stopPropagation(); setQuery(""); } else if (e.key === "Enter" && found?.[0]) goTo(found[0]); }} />
        </div>
        {found ? (
          <div className="snav-results" role="list" aria-label={t("Settings found")}>
            {found.length ? found.map((e) => (
              <div role="listitem" key={`${e.at.kind}:${"tab" in e.at ? e.at.tab : ""}:${e.card}`}>
                {nav(false, () => goTo(e), t(e.card), e.at.kind === "account" ? `${accounts.find((a) => a.id === (page.kind === "account" ? page.id : "")) ?.name ?? accounts[0]?.name} · ${placeLabel(e.at)}` : placeLabel(e.at))}
              </div>
            )) : <p className="hint snav-none">{t("No settings match “{query}”.", { query: query.trim() })}</p>}
          </div>
        ) : atList && listed ? group("users", listed.email, TABS.map((x) => <div key={x.id}>{nav(false, () => onPage({ kind: "account", id: listed.id, tab: x.id }), t(x.label))}</div>)) : <>
        {group("settings", t("Preferences"), <>
          {PREFS.map((p) => <div key={p.id}>{nav(page.kind === p.id, () => onPage({ kind: p.id }), t(p.label))}</div>)}
          {phone && hasAppSettings() && <div>{nav(page.kind === "app", () => onPage({ kind: "app" }), t(APP_PAGE.label))}</div>}
        </>)}
        {group("cloud", t("Connections"), <>
          {(ncState.available || desktop) && nav(page.kind === "nextcloud", () => onPage({ kind: "nextcloud" }), "Nextcloud", ncSub)}
          {nav(page.kind === "dav", () => onPage({ kind: "dav" }), t("Calendars and contacts"))}
        </>)}
        {group("users", t("Accounts"), <>
          {accountsNote && <div className="snav-note">{accountsNote}</div>}
          {accounts.map((a) => {
            const open = page.kind === "account" && page.id === a.id;
            return (
              <div key={a.id}>
                {nav(false, () => (phone ? setListOf(a.id) : onPage({ kind: "account", id: a.id, tab: open ? page.tab : "account" })),
                  <span className="snav-account"><span className="snav-initial" aria-hidden="true">{accountInitial(a)}</span>{a.name}</span>, a.name === a.email ? undefined : a.email, open)}
                {open && !phone && <div className="snav-tabs">{TABS.map((x) => <div key={x.id}>{nav(page.kind === "account" && page.tab === x.id, () => onPage({ kind: "account", id: a.id, tab: x.id }), t(x.label))}</div>)}</div>}
              </div>
            );
          })}
          {nav(page.kind === "add", () => onPage({ kind: "add" }), <span className="icon-label"><Icon name="plus" size={14} /> {t("Add account")}</span>)}
        </>)}
        </>}
      </nav>
      <Resizer cssVar="--settings-nav-w" storageKey="brevduva.w.settingsNav" min={200} max={440} label={t("Resize settings list")} />
      <section className="settings-panel" ref={panelRef}>
        <header className="settings-head"><h2>{title}{page.kind === "account" && account && <> <span>{account.name}</span></>}</h2><p className="hint">{blurb}</p></header>
        {panel}
      </section>
    </div>
  );
}

/**
 * Points at the card a search chose: once its page shows it (a server-backed card may take a moment), it is scrolled to,
 * opened if it was folded away, and lit up for a moment. Found by its title, as the page writes it.
 */
function useFoundCard(panel: React.RefObject<HTMLElement | null>, mark: { card: string; at: number } | null) {
  useEffect(() => {
    if (!mark) return;
    let tries = 0, lit: HTMLElement | null = null, off: ReturnType<typeof setTimeout> | undefined;
    const find = () => {
      const heads: HTMLElement[] = panel.current ? Array.from(panel.current.querySelectorAll<HTMLElement>("h3, .fold-card-title")) : [];
      const head = heads.find((h) => h.textContent?.trim() === mark.card || h.firstChild?.textContent?.trim() === mark.card);
      if (!head) return false;
      const card = (head.closest(".card") as HTMLElement | null) ?? head;
      for (let d = head.closest("details"); d; d = d.parentElement?.closest("details") ?? null) d.open = true;
      card.scrollIntoView?.({ block: "start", behavior: "smooth" });
      card.classList.add("search-found"); lit = card;
      off = setTimeout(() => card.classList.remove("search-found"), 2500);
      return true;
    };
    if (find()) return () => { clearTimeout(off); lit?.classList.remove("search-found"); };
    const timer = setInterval(() => { if (find() || ++tries > 20) clearInterval(timer); }, 100);
    return () => { clearInterval(timer); clearTimeout(off); lit?.classList.remove("search-found"); };
  }, [mark, panel]);
}

/** The colour themes (themes.ts), each drawn as a small picture of the window: header, folder sidebar, list and accent. */
// the themes in three kinds, so eleven tiles read as a choice of kind first
const THEME_GROUPS: { label: string; ids: string[] }[] = [
  { label: N_("Basic"), ids: ["auto", "light", "dark"] },
  { label: N_("Match your desktop"), ids: ["macos", "kde", "gnome"] },
  { label: N_("Colour"), ids: ["denim", "sapphire", "quartz", "indigo", "onyx"] },
];
// the dark look of the themes that follow the system's light or dark mode (themes/, styles.css), for the dark half of their tile
const DARK_SWATCH: Record<string, ThemeOption["swatch"]> = {
  auto: { header: "#16181b", nav: "#1d1f23", bg: "#16181b", accent: "#5aa9f0" },
  macos: { header: "#2b2a2f", nav: "#2b2a2f", bg: "#1e1e1e", accent: "#0a84ff" },
  kde: { header: "#202326", nav: "#202326", bg: "#141618", accent: "#3daee9" },
  gnome: { header: "#2e2e32", nav: "#2e2e32", bg: "#1d1d20", accent: "#3584e4" },
};

function Preview({ swatch, dark, className = "" }: { swatch: ThemeOption["swatch"]; dark: boolean; className?: string }) {
  const line = dark ? "#ffffff33" : "#00000022";
  return (
    <span className={`tp-face ${className}`} style={{ background: swatch.bg }}>
      <span className="tp-header" style={{ background: swatch.header }} />
      <span className="tp-body">
        <span className="tp-nav" style={{ background: swatch.nav }}><span style={{ background: swatch.accent }} /></span>
        <span className="tp-main"><span style={{ background: line }} /><span style={{ background: line }} /><span className="tp-btn" style={{ background: swatch.accent }} /></span>
      </span>
    </span>
  );
}

function ThemePicker() {
  const [current, setTheme] = useSavedPref("theme");
  const grouped = new Set(THEME_GROUPS.flatMap((g) => g.ids));
  const sections = [
    ...THEME_GROUPS.map((g) => ({ label: t(g.label), items: THEMES.filter((x) => g.ids.includes(x.id)) })),
    { label: "", items: THEMES.filter((x) => !grouped.has(x.id)) },
  ].filter((s) => s.items.length);
  // one radio group: Tab reaches the chosen tile, the arrow keys move along all of them (and choose, as radios do)
  const order = sections.flatMap((s) => s.items);
  const focusable = order.some((x) => x.id === current) ? current : order[0]?.id;
  const tiles = useRef(new Map<string, HTMLButtonElement>());
  const onKey = (e: React.KeyboardEvent, i: number) => {
    const to = e.key === "ArrowRight" || e.key === "ArrowDown" ? (i + 1) % order.length
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (i - 1 + order.length) % order.length
      : e.key === "Home" ? 0 : e.key === "End" ? order.length - 1 : -1;
    if (to < 0) return;
    e.preventDefault();
    const next = order[to]!;
    setTheme(next.id);
    tiles.current.get(next.id)?.focus();
  };
  const tile = (th: ThemeOption) => {
    const split = th.followsSystem && DARK_SWATCH[th.id];
    return (
      <button key={th.id} ref={(el) => { if (el) tiles.current.set(th.id, el); else tiles.current.delete(th.id); }}
        role="radio" aria-checked={current === th.id} tabIndex={th.id === focusable ? 0 : -1}
        className={`theme-option${current === th.id ? " on" : ""}`} onClick={() => setTheme(th.id)} onKeyDown={(e) => onKey(e, order.indexOf(th))}
        title={split ? t("{theme}: light or dark as your system is set", { theme: t(th.label) }) : undefined}>
        <span className="theme-preview" aria-hidden="true">
          <Preview swatch={th.swatch} dark={th.dark} />
          {split && <Preview swatch={split} dark className="tp-dark" />}
        </span>
        <span className="theme-name">{t(th.label)}</span>
      </button>
    );
  };
  return (
    <div className="theme-groups" role="radiogroup" aria-label={t("Theme")}>
      {sections.map((s) => (
        <div key={s.label} className="theme-group">
          {s.label && <h4 className="settings-subhead">{s.label}</h4>}
          <div className="theme-grid">{s.items.map(tile)}</div>
        </div>
      ))}
    </div>
  );
}

/** Desktop app: where Nextcloud Talk conversations (meetings, chats a mail was shared to) open (desktop/src/talk.ts). */
function TalkAppSetting() {
  const [s, setS] = useState<{ hubbub: boolean; talk: string | null; choice: "hubbub" | "talk" | "web" | null } | null>(null);
  const { run, note, setErr } = useRun();
  useEffect(() => { desktop?.talkApps?.().then(setS).catch((e) => setErr(e.message)); }, [setErr]);
  if (!s) return note;
  const pick = (v: string) => run(async () => { const c = v === "ask" ? null : (v as "hubbub" | "talk" | "web"); await desktop?.setTalkApp?.(c); setS({ ...s, choice: c }); }, t("Saved"));
  const both = s.hubbub && s.talk;
  const found = [s.hubbub && "Hubbub", s.talk && "Nextcloud Talk"].filter(Boolean).join(t(" or "));
  return (
    <div className="nc-talk-app">
      <p className="hint">
        {found ? t("Meetings (Join meeting) and chats a mail was shared to open in {apps}, found on this computer.", { apps: found }) : t("Meetings (Join meeting) and chats a mail was shared to open in Talk on the web: neither Hubbub nor Nextcloud Talk was found on this computer.")}
        {s.talk && <> {t("Nextcloud Talk cannot be opened at a conversation by other apps: it starts, and the conversation's link is copied.")}</>}
      </p>
      {(both || s.choice) && (
        <Field label={t("Open conversations in")}>
          <select value={s.choice ?? "ask"} onChange={(e) => pick(e.target.value)}>
            {both && <option value="ask">{t("Ask each time")}</option>}
            {!both && <option value="ask">{t("Automatically")}</option>}
            {s.hubbub && <option value="hubbub">Hubbub</option>}
            {s.talk && <option value="talk">Nextcloud Talk</option>}
            <option value="web">{t("Web browser")}</option>
          </select>
        </Field>
      )}
      {note}
    </div>
  );
}
