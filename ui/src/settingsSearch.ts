/**
 * Searching Settings: every card of every page, with the words people may look for it by, in English and Swedish (the
 * words are translated like any text). A result opens the page and points at the card (Settings.tsx), opening it when it
 * is folded away as Advanced. No React, so the tests run it as it is (ui/test/settingsSearch.test.ts); a component test
 * checks that every card on the pages has an entry here.
 */
import { N_, t } from "./i18n.ts";
import { APP_PAGE, PREFS, TABS, tabOf, type AccountTab, type PrefPage } from "./settingsPages.ts";

export type SearchPlace = { kind: PrefPage | "nextcloud" | "dav" | "app" } | { kind: "account"; tab: AccountTab };
/** A card: where it is, its title as the page writes it (the text key), and the other words it is found by. */
export interface SearchEntry { at: SearchPlace; card: string; words: string }

const p = (kind: PrefPage | "nextcloud" | "dav" | "app") => ({ kind });
const a = (tab: AccountTab) => ({ kind: "account" as const, tab });

export const SEARCH: SearchEntry[] = [
  { at: p("reading"), card: N_("Messages"), words: N_("split inbox, important, read receipt, mark as read, conversation, threads, order, newest first, oldest first, images, remote content") },
  { at: p("reading"), card: N_("Smart folders"), words: N_("unified inbox, all inboxes, flagged, unread, today") },
  { at: p("writing"), card: N_("Sending"), words: N_("undo send, delay, send later, outbox, reply, quote") },
  { at: p("writing"), card: N_("Format"), words: N_("rich text, plain text, html, font, read receipt") },
  { at: p("writing"), card: N_("Signatures"), words: N_("signature, sign-off") },
  { at: p("writing"), card: N_("Templates"), words: N_("canned replies, saved message, template") },
  { at: p("notifications"), card: N_("Notifications|on this computer"), words: N_("notify, alert, banner, sound, new mail, reminders, calendar events, folders") },
  { at: p("notifications"), card: N_("Quiet hours"), words: N_("do not disturb, night, weekend, mute, silence") },
  { at: p("notifications"), card: N_("VIPs"), words: N_("important people, favourite senders, star") },
  { at: p("privacy"), card: N_("Privacy"), words: N_("remember last view, images, load images, trusted senders, spotlight, crash reports, tracking") },
  { at: p("look"), card: N_("Theme"), words: N_("dark mode, light mode, colours, appearance") },
  { at: p("look"), card: N_("Language and dates"), words: N_("language, Swedish, English, date format, time format, 24-hour clock, 12-hour clock") },
  { at: p("look"), card: N_("Message list"), words: N_("density, compact, preview lines, columns, sender pictures") },
  { at: p("keyboard"), card: N_("New message from anywhere"), words: N_("global shortcut, hotkey, compose") },
  { at: p("keyboard"), card: N_("Shortcuts in Brevduva"), words: N_("keyboard shortcuts, keys, hotkeys") },
  { at: p("smart"), card: N_("Smart features"), words: N_("AI, language model, summaries, suggested replies, writing help, translate, meetings, add to calendar, catch up, turn off, features") },
  { at: p("smart"), card: N_("What they do"), words: N_("turn off, turn on, features, summaries, writing help, translate, search in plain words, catch up, calendar") },
  { at: p("smart"), card: N_("Model"), words: N_("Qwen, download, model file, GGUF, llama") },
  { at: p("app"), card: N_("Updates"), words: N_("update, new version, check for updates, automatically") },
  { at: p("app"), card: N_("In the system"), words: N_("default mail app, mail links, mailto, system tray, icon") },
  { at: p("app"), card: N_("Troubleshooting"), words: N_("logs, log folder, data folder, reload, restart") },
  { at: p("app"), card: N_("About Brevduva"), words: N_("GitHub, source code, licences, licenses, open source, version") },
  { at: p("app"), card: N_("Quit Brevduva"), words: N_("exit, close, stop") },
  { at: p("nextcloud"), card: N_("Your Nextcloud"), words: N_("Nextcloud, connect, disconnect, app password, address, sign in") },
  { at: p("nextcloud"), card: N_("Used for"), words: N_("Files, attachments, Talk, meetings, Hubbub, status") },
  { at: p("dav"), card: N_("Connect a CalDAV or CardDAV server"), words: N_("CalDAV, CardDAV, calendars, address books, contacts, server") },
  { at: p("dav"), card: N_("Reminders"), words: N_("event reminders, alarm, default reminder, notify before") },
  { at: p("dav"), card: N_("Invitations"), words: N_("meeting invitations, invites, accept, decline, which calendar") },
  { at: p("dav"), card: N_("Subscribed calendars"), words: N_("subscribe, ics, webcal, holidays, calendar link") },
  { at: a("account"), card: N_("Account"), words: N_("account name, email address") },
  { at: a("account"), card: N_("Incoming mail (IMAP)"), words: N_("IMAP, server, port, security, TLS, user name, password") },
  { at: a("account"), card: N_("Outgoing mail (SMTP)"), words: N_("SMTP, server, port, security, TLS, user name, password") },
  { at: a("account"), card: N_("Mail server name"), words: N_("SPF, DKIM, DMARC, authentication results, sender checks") },
  { at: a("account"), card: N_("Remove account"), words: N_("delete account") },
  { at: a("senders"), card: N_("Sender addresses"), words: N_("identity, alias, from address, display name, signature") },
  { at: a("filters"), card: N_("Out of office"), words: N_("vacation, automatic reply, away") },
  { at: a("filters"), card: N_("Filter rules"), words: N_("rules, Sieve, sort, move automatically") },
  { at: a("labels"), card: N_("Labels"), words: N_("tags, keywords, colours") },
  { at: a("labels"), card: N_("Saved searches"), words: N_("search folders, saved search") },
  { at: a("encryption"), card: N_("Your keys and certificates"), words: N_("PGP, OpenPGP, S/MIME, sign, encrypt, private key, certificate") },
  { at: a("encryption"), card: N_("Other people's keys"), words: N_("public keys, encrypt to") },
  { at: a("search"), card: N_("How much mail to keep in sync"), words: N_("sync, older mail, download, months, years") },
  { at: a("search"), card: N_("Reading offline"), words: N_("offline, no connection, attachments, disk space") },
  { at: a("search"), card: N_("New mail in other folders"), words: N_("IDLE, push, extra connections, check folders") },
  { at: a("search"), card: N_("Search inside message text"), words: N_("full-text search, index, body") },
];

/** The page a place is, as the menu names it ("Privacy", or "Sync and search" for an account's tab). */
export const placeLabel = (at: SearchPlace) =>
  at.kind === "account" ? t(tabOf(at.tab).label) : at.kind === "nextcloud" ? "Nextcloud" : at.kind === "dav" ? t("Calendars and contacts") : at.kind === "app" ? t(APP_PAGE.label)
  : t(PREFS.find((x) => x.id === at.kind)!.label);

/** Lower case, without accents, so "sakerhet" finds "säkerhet" and "e-post" finds "epost". */
const fold = (s: string) => s.toLocaleLowerCase().normalize("NFD").replace(/[̀-ͯ]/g, "").replace(/[-‐]/g, "");
const wordsOf = (s: string) => fold(s).split(/[^\p{L}\p{N}/]+/u).filter(Boolean);

/**
 * The cards a search finds (`app`: those of the page only phones have, too), best first: every word typed must begin a word of the card (its title, page, or the words
 * it is found by, in the language shown or in English). A match in the title counts most.
 */
export function searchSettings(query: string, { accounts = true, app = false } = {}): SearchEntry[] {
  const q = wordsOf(query);
  if (!q.length) return [];
  const found: { e: SearchEntry; score: number; i: number }[] = [];
  SEARCH.forEach((e, i) => {
    if ((e.at.kind === "account" && !accounts) || (e.at.kind === "app" && !app)) return;
    const title = [...wordsOf(t(e.card)), ...wordsOf(e.card.split("|")[0]!)];
    const rest = [...wordsOf(placeLabel(e.at)), ...wordsOf(t(e.words)), ...wordsOf(e.words)];
    let score = 0;
    for (const w of q) {
      if (title.some((x) => x.startsWith(w))) score += 3;
      else if (rest.some((x) => x.startsWith(w))) score += 1;
      else return;
    }
    found.push({ e, score, i });
  });
  return found.sort((x, y) => y.score - x.score || x.i - y.i).map((f) => f.e);
}

/** Every page there is to search, so a test can tell that none was forgotten. */
export const SEARCH_PAGES = [...PREFS.map((x) => x.id), "nextcloud", "dav", "app", ...TABS.map((x) => `account:${x.id}`)];
