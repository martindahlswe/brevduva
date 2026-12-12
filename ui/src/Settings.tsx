import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Icon, type IconName } from "./icons.tsx";
import { theme } from "./theme.ts";
import { clearPersisted } from "./cache.ts";
import { AccountForm } from "./AccountForm.tsx";
import { IdentityEditor } from "./IdentityEditor.tsx";
import { IndexSettings } from "./IndexSettings.tsx";
import { SecuritySettings } from "./SecuritySettings.tsx";
import { NextcloudSettings } from "./NextcloudSettings.tsx";
import { DavSettings } from "./DavSettings.tsx";
import { LabelSettings } from "./LabelSettings.tsx";
import { FilterSettings, type FilterDraft } from "./FilterSettings.tsx";
import { useNc } from "./nc.ts";
import { desktop } from "./embed.ts";
import { usePref } from "./prefs.ts";
import { useSplitInbox } from "./screener.ts";
import { LIST_LAYOUTS, LayoutIcon } from "./listLayout.tsx";
import { THEMES, type ThemeOption } from "./themes.ts";
import { setReadReceipts, stopImagesFrom, useReaderPrefs } from "./readerPrefs.ts";
import { EmptyState, useDialog } from "./ui.tsx";
import { Field, confirmDiscard, useRun, useSavedPref } from "./settingsKit.tsx";
import { ShortcutSettings } from "./ShortcutSettings.tsx";
import { Keys } from "./Help.tsx";
import { useKeyMap } from "./commands.ts";

export type AccountTab = "account" | "senders" | "filters" | "labels" | "encryption" | "search";
type PrefPage = "reading" | "writing" | "privacy" | "look";
export type SettingsPage = { kind: PrefPage } | { kind: "nextcloud" } | { kind: "dav" } | { kind: "add" } | { kind: "account"; id: string; tab: AccountTab; draft?: FilterDraft };

const PREFS: { id: PrefPage; label: string; blurb: string }[] = [
  { id: "reading", label: "Reading", blurb: "How messages are listed, the split inbox, and what happens when a sender asks for a read receipt." },
  { id: "writing", label: "Writing", blurb: "Sending, rich or plain text, read receipts you ask for, templates and signatures." },
  { id: "privacy", label: "Notifications and privacy", blurb: "Notifications for new mail and calendar events, what is kept on this computer, and whose images load by themselves." },
  { id: "look", label: "Appearance and keyboard", blurb: "Theme, message list, dates and times, and keyboard shortcuts." },
];

const TABS: { id: AccountTab; label: string; blurb: string }[] = [
  { id: "account", label: "Account and servers", blurb: "How this account is labelled, its main address, and where mail is read from and sent through." },
  { id: "senders", label: "Sender addresses", blurb: "The names and addresses you send from, and their signatures." },
  { id: "filters", label: "Filters and vacation", blurb: "Rules that sort incoming mail, and an automatic out-of-office reply. They run on your mail server." },
  { id: "labels", label: "Labels and saved searches", blurb: "Tags for your messages, and searches you want to keep." },
  { id: "encryption", label: "Encryption", blurb: "PGP keys and S/MIME certificates for signing and encrypting mail." },
  { id: "search", label: "Sync and search", blurb: "How much mail is kept in sync, and searching inside message text." },
];

type NotifySettings = { mutedAccounts: string[]; eventReminders: boolean };

/** New mail (for each account) and calendar events' reminders as the computer's own notifications. */
function Notifications({ accounts }: { accounts: AccountSummary[] }) {
  const [on, setOn] = useState<boolean | null>(null);
  const [more, setMore] = useState<NotifySettings | null>(null);
  const { run, note, setErr } = useRun();
  useEffect(() => {
    api<{ notifyNewMail: boolean }>("/prefs").then((p) => setOn(p.notifyNewMail)).catch((e) => setErr(e.message));
    // (only the desktop app shows notifications; an older service has no such settings)
    if (desktop) api<NotifySettings>("/desktop/notify").then(setMore).catch(() => {});
  }, [setErr]);
  if (on === null) return null;
  const change = async (v: boolean) => {
    setOn(v);
    if (!(await run(() => api("/prefs", { method: "PATCH", body: JSON.stringify({ notifyNewMail: v }) }), "Saved"))) setOn(!v);
  };
  const changeMore = async (patch: Partial<NotifySettings>) => {
    if (!more) return;
    const before = more;
    setMore({ ...more, ...patch });
    if (!(await run(() => api("/desktop/notify", { method: "PATCH", body: JSON.stringify(patch) }), "Saved"))) setMore(before);
  };
  const muted = new Set(more?.mutedAccounts ?? []);
  return (
    <section className="card">
      <h3>Notifications</h3>
      <label className="check-row">
        <input type="checkbox" checked={on} onChange={(e) => change(e.target.checked)} />
        <span><b>Show a notification for new mail</b>
          <span className="field-hint">New unread mail in your inboxes appears in your computer's notifications, with the sender and subject, and buttons to reply, archive or mark it as read. It goes away once you read the message.</span></span>
      </label>
      {on && more && accounts.length > 1 && (
        <div className="check-sub" role="group" aria-label="New mail from these accounts">
          {accounts.map((a) => (
            <label key={a.id} className="check-row">
              <input type="checkbox" checked={!muted.has(a.id)} onChange={(e) => {
                const next = new Set(muted);
                if (e.target.checked) next.delete(a.id); else next.add(a.id);
                changeMore({ mutedAccounts: [...next] });
              }} />
              <span>{a.name}<span className="field-hint">{a.email}</span></span>
            </label>
          ))}
        </div>
      )}
      {more && (
        <label className="check-row">
          <input type="checkbox" checked={more.eventReminders} onChange={(e) => changeMore({ eventReminders: e.target.checked })} />
          <span><b>Remind me of calendar events</b>
            <span className="field-hint">Events with a reminder set appear in your computer's notifications when it is due, with a button to join an online meeting or snooze the reminder for 5 minutes. Reminders missed while the computer was asleep come as one notification.</span></span>
        </label>
      )}
      {note}
    </section>
  );
}

/** Templates: made from the composer ("Save this message as a template"), renamed or removed here. */
function Templates() {
  const dialog = useDialog();
  const [list, setList] = useState<{ id: string; name: string; subject: string }[] | null>(null);
  const { run, busy, note, setErr } = useRun();
  const load = () => api<{ id: string; name: string; subject: string }[]>("/templates").then(setList).catch((e) => setErr(e.message));
  useEffect(() => { load(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const rename = async (t: { id: string; name: string }) => {
    const name = await dialog.prompt({ title: "Rename template", label: "Name", initial: t.name, confirmLabel: "Rename" });
    if (name && name !== t.name) await run(async () => { await api(`/templates/${t.id}`, { method: "PATCH", body: JSON.stringify({ name }) }); await load(); }, "Template renamed");
  };
  const remove = async (t: { id: string; name: string }) => {
    if (await dialog.confirm({ title: `Remove the template “${t.name}”?`, message: "Messages you already sent with it are not changed.", confirmLabel: "Remove", danger: true }))
      await run(async () => { await api(`/templates/${t.id}`, { method: "DELETE" }); await load(); }, "Template removed");
  };
  return (
    <section className="card">
      <h3>Templates</h3>
      <p className="hint">Messages you send often. Insert one with <b>Templates</b> in the composer, where you can also save the message you are writing as a new one.</p>
      {list && list.length === 0 && <EmptyState small icon="file" title="No templates yet" text="Write a message, then save it as a template from the composer." />}
      {list && list.length > 0 && (
        <div className="list">
          {list.map((t) => (
            <div key={t.id} className="list-row">
              <div className="list-row-main">
                <div className="list-row-title"><b>{t.name}</b>{t.subject && <span className="hint"> {t.subject}</span>}</div>
                <div className="row list-row-actions">
                  <button className="btn sm" disabled={busy} onClick={() => rename(t)}>Rename…</button>
                  <button className="btn sm danger" disabled={busy} onClick={() => remove(t)}>Remove…</button>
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
      <Field label="Read receipts" hint="Some senders ask to be told when you have read their message. Mail never tells them without asking you first.">
        <select className="w-narrow" value={readReceipts} onChange={(e) => run(() => setReadReceipts(e.target.value as "ask" | "never"), "Saved")}>
          <option value="ask">Ask each time</option>
          <option value="never">Never send</option>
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
    <Field group label="Images that load automatically" hint="Never in Junk, and never for a message that failed the sender checks.">
      {imageSenders.length === 0
        ? <EmptyState small icon="image" title="No senders yet" text={<>Under a message with blocked images, choose <b>Always from …</b> to load them for that sender every time.</>} />
        : (
          <div className="list">
            {imageSenders.map((s) => (
              <div key={s} className="list-row">
                <div className="list-row-main">
                  <div className="list-row-title">{s.startsWith("@") ? <>Everyone at <b>{s.slice(1)}</b></> : <b>{s}</b>}</div>
                  <div className="row list-row-actions">
                    <button className="btn sm" disabled={busy} onClick={() => run(() => stopImagesFrom(s), "Saved")}>Remove</button>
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
        <input type="checkbox" checked={split} disabled={busy} onChange={(e) => { const on = e.target.checked; run(() => setSplit(on), "Saved"); }} />
        <span><b>Split inbox: Important, Newsletters, Notifications, Screener</b>
          <span className="field-hint">The Inbox shows tabs by the kind of mail. People writing to you for the first time wait in the Screener until you let them in. New-mail notifications and the unread count are only for Important mail.</span></span>
      </label>
      {note}
    </>
  );
}

function Reading() {
  const [threads, setThreads] = useSavedPref("threads");
  return (
    <div className="stack">
      <section className="card">
        <h3>Messages</h3>
        <label className="check-row">
          <input type="checkbox" checked={threads} onChange={(e) => setThreads(e.target.checked)} />
          <span><b>Group messages into conversations</b><span className="field-hint">Replies are shown together as one row. You can switch this from the list header too.</span></span>
        </label>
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
      <h3>Smart folders</h3>
      <p className="hint">Lists in the sidebar that gather mail from all your accounts and folders.</p>
      <label className="check-row">
        <input type="checkbox" checked={starred} onChange={(e) => setStarred(e.target.checked)} />
        <span><b>Starred</b><span className="field-hint">Every starred message, wherever it is filed (not in Junk or Trash).</span></span>
      </label>
      <label className="check-row">
        <input type="checkbox" checked={unread} onChange={(e) => setUnread(e.target.checked)} />
        <span><b>Unread</b><span className="field-hint">Every unread message, wherever it is filed (not in Junk, Trash, Sent or Drafts).</span></span>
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
        <h3>Sending</h3>
        <Field label="Undo send" hint="After you press Send the message waits this long, so you can still take it back. It is kept safely on the server, so closing the tab does not lose it.">
          <select className="w-narrow" value={undoSend} onChange={(e) => setUndoSend(Number(e.target.value))}>
            <option value={0}>Off: send immediately</option>
            <option value={5}>5 seconds</option><option value={10}>10 seconds</option><option value={20}>20 seconds</option><option value={30}>30 seconds</option>
          </select>
        </Field>
        <label className="check-row">
          <input type="checkbox" checked={readReceipt} onChange={(e) => setReadReceipt(e.target.checked)} />
          <span><b>Ask for a read receipt by default</b><span className="field-hint">New messages ask the recipient's mail program to confirm when the message is opened. You can change it per message under More in the composer. Many people and programs never send one.</span></span>
        </label>
      </section>
      <section className="card">
        <h3>Format</h3>
        <Field label="Write new messages as" hint="Plain text has no fonts, colours or pictures in the text, and looks the same in every mail program. You can switch for each message under More in the composer.">
          <select className="w-narrow" value={format} onChange={(e) => setFormat(e.target.value as "rich" | "plain")}>
            <option value="rich">Rich text</option>
            <option value="plain">Plain text</option>
          </select>
        </Field>
        <label className="check-row">
          <input type="checkbox" checked={replyFormat} onChange={(e) => setReplyFormat(e.target.checked)} />
          <span><b>Reply in the format of the original</b><span className="field-hint">A reply to a plain-text message is written as plain text, and a reply to a rich one as rich text. When off, replies are written like new messages.</span></span>
        </label>
      </section>
      <Templates />
      {accounts.length > 0 && (
        <section className="card">
          <h3>Signatures</h3>
          <p className="hint">Each sender address has its own signature, set under the account's <b>Sender addresses</b>.</p>
          <div className="row">
            {accounts.map((a) => <button key={a.id} className="btn sm" onClick={() => onPage({ kind: "account", id: a.id, tab: "senders" })}>{a.name}: Sender addresses</button>)}
          </div>
        </section>
      )}
    </div>
  );
}

function Privacy({ accounts }: { accounts: AccountSummary[] }) {
  const [remember, setRemember] = useSavedPref("persist");
  return (
    <div className="stack">
      <Notifications accounts={accounts} />
      <section className="card">
        <h3>Privacy</h3>
        <label className="check-row">
          <input type="checkbox" checked={remember} onChange={(e) => {
            if (!e.target.checked) { clearPersisted(); localStorage.removeItem("ncmail.last"); }
            setRemember(e.target.checked);
          }} />
          <span><b>Remember my last view so the app starts instantly</b>
            <span className="field-hint">Keeps the senders and subjects of recently viewed lists on this computer. Turn it off on a shared computer; this also clears what was stored.</span></span>
        </label>
        <ImageSenders />
      </section>
    </div>
  );
}

function DateStyleField() {
  const [style, setStyle] = useSavedPref("dateStyle");
  const sample = new Date(2026, 11, 7, 14, 30);
  const example = (v: "auto" | "24h" | "12h") => new Intl.DateTimeFormat(v === "24h" ? "en-GB" : v === "12h" ? "en-US" : [], { day: "numeric", month: "long", year: "numeric", hour: "numeric", minute: "2-digit", ...(v === "24h" ? { hourCycle: "h23" as const } : v === "12h" ? { hourCycle: "h12" as const } : {}) }).format(sample);
  return (
    <Field label="Dates and times" hint="Used everywhere: the message list, the reader, the calendar and contacts.">
      <select className="w-auto" value={style} onChange={(e) => setStyle(e.target.value as typeof style)}>
        <option value="auto">As your system shows them ({example("auto")})</option>
        <option value="24h">24-hour clock, day first ({example("24h")})</option>
        <option value="12h">12-hour clock, month first ({example("12h")})</option>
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
  return (
    <section className="card">
      <h3>Message list</h3>
      <Field group label="Layout">
        <div className="layout-pick">
          {LIST_LAYOUTS.map((l) => (
            <button key={l.id} className={layout === l.id ? "on" : ""} aria-pressed={layout === l.id}
              onClick={() => { setLayout(l.id); if (l.id === "table" && pane === "right") setPane("below"); }}>
              <LayoutIcon layout={l.id} /><b>{l.label}</b><span className="field-hint">{l.hint}</span>
            </button>
          ))}
        </div>
      </Field>
      {layout === "preview" && (
        <Field group label="Preview text" hint={<>Taken from the account's text index (<b>Sync and search</b> in the account's settings). Without it the rows show no preview.</>}>
          <div className="seg w-auto">
            <button className={lines === 1 ? "on" : ""} aria-pressed={lines === 1} onClick={() => setLines(1)}>1 line</button>
            <button className={lines === 2 ? "on" : ""} aria-pressed={lines === 2} onClick={() => setLines(2)}>2 lines</button>
          </div>
        </Field>
      )}
      <Field group label="Reading pane" hint="Off opens a message over the list; Back or Esc returns to it.">
        <div className="seg w-auto">
          {(["right", "below", "off"] as const).map((p) => <button key={p} className={pane === p ? "on" : ""} aria-pressed={pane === p} onClick={() => setPane(p)}>{p === "right" ? "Right" : p === "below" ? "Below" : "Off"}</button>)}
        </div>
      </Field>
      <label className="check-row">
        <input type="checkbox" checked={pictures} disabled={layout === "compact" || layout === "table"} onChange={(e) => setPictures(e.target.checked)} />
        <span><b>Sender pictures</b><span className="field-hint">Contact photo, or initials on a colour. The Compact and Table layouts have none.</span></span>
      </label>
      <label className="check-row">
        <input type="checkbox" checked={groups} onChange={(e) => setGroups(e.target.checked)} />
        <span><b>Group by date</b><span className="field-hint">Headings for Today, Yesterday, earlier this week and so on, when the list is sorted by date.</span></span>
      </label>
    </section>
  );
}

function Look() {
  const [themeId] = usePref("theme");
  const keys = useKeyMap();
  return (
    <div className="stack">
      <section className="card">
        <h3>Theme</h3>
        <ThemePicker />
        <p className="hint">
          {themeId !== "auto"
            ? <>The theme is kept on this computer. Messages follow it too: in a dark theme, a message can still be shown in its own colours with Show original.</>
            : theme.enabled
            ? <>Automatic: accent colour, logo and dark mode follow your Nextcloud instance{theme.name ? <> (<b>{theme.name}</b>)</> : null}.</>
            : <>Automatic: a built-in blue accent, light or dark as your system is set.</>}
        </p>
        <DateStyleField />
      </section>
      <MessageListSettings />
      <section className="card">
        <h3>Keyboard</h3>
        <p className="hint"><Keys list={keys.palette ?? []} /> opens the command palette: type what you want to do, a folder, a label or a person. <Keys list={keys.help ?? []} /> lists every shortcut. Change one by clicking Change and pressing the new keys; for a sequence, press them one after the other.</p>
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
      title: `Remove “${account.name}”?`,
      message: "Its sender addresses and its local mail index are removed from this app. Mail on the server is not touched, and you can add the account again.",
      confirmLabel: "Remove account", danger: true,
    }))) return;
    if (await run(() => api(`/accounts/${account.id}`, { method: "DELETE" }), `Removed ${account.name}`)) onRemoved();
  };
  return (
    <section className="card danger-zone">
      <h3>Remove account</h3>
      <p className="hint">Removes this account, its sender addresses and its local mail index from this app. Mail on the server is not touched.</p>
      <div><button className="btn danger" disabled={busy} onClick={remove}>{busy ? "Removing…" : "Remove account…"}</button></div>
      {note}
    </section>
  );
}

const samePage = (a: SettingsPage, b: SettingsPage) => JSON.stringify(a) === JSON.stringify(b);

export function Settings({ accounts, page, onPage: setPage, onChanged, onAdded, onRemoved }: {
  accounts: AccountSummary[]; page: SettingsPage; onPage: (p: SettingsPage) => void;
  onChanged: () => void; onAdded: (a: AccountSummary) => void; onRemoved: () => void;
}) {
  const ncState = useNc();
  const dialog = useDialog();
  // another page: unsaved edits on this one are asked about first
  const onPage = async (p: SettingsPage) => { if (!samePage(p, page) && (await confirmDiscard(dialog))) setPage(p); };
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
    title = pref.label; blurb = pref.blurb;
    panel = pref.id === "reading" ? <Reading /> : pref.id === "writing" ? <Writing accounts={accounts} onPage={onPage} /> : pref.id === "privacy" ? <Privacy accounts={accounts} /> : <Look />;
  }
  if (page.kind === "nextcloud") { title = "Nextcloud"; blurb = "Your connection to Nextcloud, and what Mail uses it for."; panel = <NextcloudSettings onCalendars={() => onPage({ kind: "dav" })} talk={desktop?.talkApps ? <TalkAppSetting /> : null} />; }
  if (page.kind === "dav") { title = "Calendars and contacts"; blurb = "Calendars for the calendar and for invitations, and address books for recipient suggestions: your Nextcloud's, or any CalDAV and CardDAV server's."; panel = <DavSettings accounts={accounts} />; }
  if (page.kind === "add") {
    title = "Add an account"; blurb = "Connect a mail account with its address and password: the servers are found for you. Passwords are stored encrypted.";
    panel = <AccountForm mode="add" onDone={onAdded} onCancel={accounts.length ? () => onPage({ kind: "reading" }) : undefined} />;
  } else if (page.kind === "account" && account) {
    const tab = TABS.find((t) => t.id === page.tab) ?? TABS[0]!;
    title = `${account.name} · ${tab.label}`; blurb = tab.blurb;
    panel = tab.id === "account" ? (
      <div className="stack">
        <AccountForm key={`d-${account.id}`} mode="details" account={account} onDone={() => onChanged()} />
        <AccountForm key={`s-${account.id}`} mode="servers" account={account} onDone={() => onChanged()} />
        <RemoveAccount account={account} onRemoved={onRemoved} />
      </div>
    ) : tab.id === "senders" ? <IdentityEditor key={account.id} account={account} onChanged={onChanged} />
      : tab.id === "filters" ? <FilterSettings key={account.id} account={account} draft={page.draft} />
      : tab.id === "labels" ? <LabelSettings key={account.id} account={account} />
      : tab.id === "encryption" ? <SecuritySettings key={account.id} account={account} />
      : <IndexSettings key={account.id} account={account} onChanged={onChanged} />;
  }

  const section = pref ? "Preferences" : page.kind === "nextcloud" || page.kind === "dav" ? "Connections" : "Accounts";
  const ncSub = !ncState.available ? "Not set up" : !ncState.connected ? "Not connected" : ncState.valid === false ? "Needs reconnecting" : `Connected as ${ncState.user}`;
  return (
    <div className="settings">
      <nav className="settings-nav" aria-label="Settings">
        <h2>Settings</h2>
        {group("settings", "Preferences", PREFS.map((p) => <div key={p.id}>{nav(page.kind === p.id, () => onPage({ kind: p.id }), p.label)}</div>))}
        {group("cloud", "Connections", <>
          {(ncState.available || desktop) && nav(page.kind === "nextcloud", () => onPage({ kind: "nextcloud" }), "Nextcloud", ncSub)}
          {nav(page.kind === "dav", () => onPage({ kind: "dav" }), "Calendars and contacts")}
        </>)}
        {group("users", "Accounts", <>
          {accounts.map((a) => {
            const open = page.kind === "account" && page.id === a.id;
            return (
              <div key={a.id}>
                {nav(false, () => onPage({ kind: "account", id: a.id, tab: open ? page.tab : "account" }),
                  <span className="snav-account"><span className="snav-initial" aria-hidden="true">{(a.name || a.email).trim().charAt(0).toUpperCase()}</span>{a.name}</span>, a.email, open)}
                {open && <div className="snav-tabs">{TABS.map((t) => <div key={t.id}>{nav(page.kind === "account" && page.tab === t.id, () => onPage({ kind: "account", id: a.id, tab: t.id }), t.label)}</div>)}</div>}
              </div>
            );
          })}
          {nav(page.kind === "add", () => onPage({ kind: "add" }), <span className="icon-label"><Icon name="plus" size={14} /> Add account</span>)}
        </>)}
      </nav>
      <section className="settings-panel">
        <header className="settings-head">{section && <div className="settings-crumb">{section}</div>}<h2>{title}</h2><p className="hint">{blurb}</p></header>
        {panel}
      </section>
    </div>
  );
}

/** The colour themes (themes.ts), each drawn as a small picture of the window: header, folder sidebar, list and accent. */
// the themes in three kinds, so eleven tiles read as a choice of kind first
const THEME_GROUPS: { label: string; ids: string[] }[] = [
  { label: "Basic", ids: ["auto", "light", "dark"] },
  { label: "Match your desktop", ids: ["macos", "kde", "gnome"] },
  { label: "Colour", ids: ["denim", "sapphire", "quartz", "indigo", "onyx"] },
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
    ...THEME_GROUPS.map((g) => ({ label: g.label, items: THEMES.filter((t) => g.ids.includes(t.id)) })),
    { label: "", items: THEMES.filter((t) => !grouped.has(t.id)) },
  ].filter((s) => s.items.length);
  // one radio group: Tab reaches the chosen tile, the arrow keys move along all of them (and choose, as radios do)
  const order = sections.flatMap((s) => s.items);
  const focusable = order.some((t) => t.id === current) ? current : order[0]?.id;
  const tiles = useRef(new Map<string, HTMLButtonElement>());
  const onKey = (e: React.KeyboardEvent, i: number) => {
    const to = e.key === "ArrowRight" || e.key === "ArrowDown" ? (i + 1) % order.length
      : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (i - 1 + order.length) % order.length
      : e.key === "Home" ? 0 : e.key === "End" ? order.length - 1 : -1;
    if (to < 0) return;
    e.preventDefault();
    const t = order[to]!;
    setTheme(t.id);
    tiles.current.get(t.id)?.focus();
  };
  const tile = (t: ThemeOption) => {
    const split = t.followsSystem && DARK_SWATCH[t.id];
    return (
      <button key={t.id} ref={(el) => { if (el) tiles.current.set(t.id, el); else tiles.current.delete(t.id); }}
        role="radio" aria-checked={current === t.id} tabIndex={t.id === focusable ? 0 : -1}
        className={`theme-option${current === t.id ? " on" : ""}`} onClick={() => setTheme(t.id)} onKeyDown={(e) => onKey(e, order.indexOf(t))}
        title={split ? `${t.label}: light or dark as your system is set` : undefined}>
        <span className="theme-preview" aria-hidden="true">
          <Preview swatch={t.swatch} dark={t.dark} />
          {split && <Preview swatch={split} dark className="tp-dark" />}
        </span>
        <span className="theme-name">{t.label}</span>
      </button>
    );
  };
  return (
    <div className="theme-groups" role="radiogroup" aria-label="Theme">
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
  const pick = (v: string) => run(async () => { const c = v === "ask" ? null : (v as "hubbub" | "talk" | "web"); await desktop?.setTalkApp?.(c); setS({ ...s, choice: c }); }, "Saved");
  const both = s.hubbub && s.talk;
  const found = [s.hubbub && "Hubbub", s.talk && "Nextcloud Talk"].filter(Boolean).join(" or ");
  return (
    <section className="card">
      <h3>Nextcloud Talk</h3>
      <p className="hint">
        Meetings (Join meeting) and chats a mail was shared to open {found ? <>in {found}, found on this computer</> : <>in Talk on the web: neither Hubbub nor Nextcloud Talk was found on this computer</>}.
        {s.talk && <> Nextcloud Talk cannot be opened at a conversation by other apps: it starts, and the conversation's link is copied.</>}
      </p>
      {(both || s.choice) && (
        <Field label="Open conversations in">
          <select className="w-narrow" value={s.choice ?? "ask"} onChange={(e) => pick(e.target.value)}>
            {both && <option value="ask">Ask each time</option>}
            {!both && <option value="ask">Automatically</option>}
            {s.hubbub && <option value="hubbub">Hubbub</option>}
            {s.talk && <option value="talk">Nextcloud Talk</option>}
            <option value="web">Web browser</option>
          </select>
        </Field>
      )}
      {note}
    </section>
  );
}
