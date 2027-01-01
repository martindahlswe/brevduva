/**
 * The pages of Settings (Settings.tsx) and what its menu says about them: the preference pages and an account's tabs with
 * their blurbs, which section a page is in, the Nextcloud entry's line under it, and the examples of the date styles. No
 * React, no page, so the tests run it as it is (ui/test/settingsPages.test.ts).
 */
import type { NcState } from "./nc.ts";
import { N_, intlLocale, t } from "./i18n.ts";

export type AccountTab = "account" | "senders" | "filters" | "labels" | "encryption" | "search";
export type PrefPage = "reading" | "writing" | "notifications" | "privacy" | "look" | "keyboard" | "smart";

export const PREFS: { id: PrefPage; label: string; blurb: string }[] = [
  { id: "reading", label: N_("Reading"), blurb: N_("How messages are listed, the split inbox, and what happens when a sender asks for a read receipt.") },
  { id: "writing", label: N_("Writing"), blurb: N_("Sending, rich or plain text, read receipts you ask for, templates and signatures.") },
  // one topic a page (until 1.6.2 notifications shared a page with privacy, and the shortcuts one with the look):
  // "privacy" and "look" are still those pages' ids, so a link to either still opens the page it means
  { id: "notifications", label: N_("Notifications|on this computer"), blurb: N_("Notifications for new mail and calendar events, quiet hours, and your VIPs.") },
  { id: "privacy", label: N_("Privacy"), blurb: N_("What is kept on this computer, whose images load by themselves, Spotlight and crash reports.") },
  { id: "look", label: N_("Appearance"), blurb: N_("Theme, language, dates and times, and the message list.") },
  { id: "keyboard", label: N_("Keyboard"), blurb: N_("Keyboard shortcuts, and the shortcut that opens a new message from anywhere.") },
  { id: "smart", label: N_("Smart features"), blurb: N_("Summaries, suggested replies, what you need to do, writing help, translation and search in plain words, by a language model on this computer. Off until you turn them on.") },
];

export const TABS: { id: AccountTab; label: string; blurb: string }[] = [
  { id: "account", label: N_("Account and servers"), blurb: N_("How this account is labelled, its main address, and where mail is read from and sent through.") },
  { id: "senders", label: N_("Sender addresses"), blurb: N_("The names and addresses you send from, and their signatures.") },
  { id: "filters", label: N_("Filters and vacation"), blurb: N_("Rules that sort incoming mail, and an automatic out-of-office reply. They run on your mail server.") },
  { id: "labels", label: N_("Labels and saved searches"), blurb: N_("Tags for your messages, and searches you want to keep.") },
  { id: "encryption", label: N_("Encryption"), blurb: N_("PGP keys and S/MIME certificates for signing and encrypting mail.") },
  { id: "search", label: N_("Sync and search"), blurb: N_("How much mail is kept in sync, and searching inside message text.") },
];

/** An account's tab (the first, Account and servers, for one that isn't there). */
export const tabOf = (id: AccountTab) => TABS.find((x) => x.id === id) ?? TABS[0]!;
/** Whether two pages are the same page (another one: unsaved edits are asked about first). */
export const samePage = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
/** The app's own choices, which a computer has in its menus: a page on phones only (AppSettings.tsx). */
export const APP_PAGE = { label: N_("App and updates"), blurb: N_("Updates, opening mail links, help when something looks wrong, and quitting.") };

/** The section of the menu a page is in, shown above its title. */
export const sectionOf = (kind: string) =>
  kind === "app" || PREFS.some((p) => p.id === kind) ? t("Preferences") : kind === "nextcloud" || kind === "dav" ? t("Connections") : t("Accounts");
/** The line under Nextcloud in the menu: not set up, not connected, needing reconnecting, or who it is connected as. */
export const ncSubtitle = (nc: Pick<NcState, "available" | "connected" | "connections" | "user">) =>
  !nc.available ? t("Not set up") : !nc.connected ? t("Not connected") : nc.connections.some((c) => c.valid === false) ? t("Needs reconnecting")
  : nc.connections.length > 1 ? t("{count} connected", { count: nc.connections.length }) : t("Connected as {user}", { user: nc.user });
/** The letter an account is shown with in the menu. */
export const accountInitial = (a: { name: string; email: string }) => (a.name || a.email).trim().charAt(0).toUpperCase();
/** A date and time as each date style writes it, for the choices in Settings (in Swedish, Swedish words whatever the style). */
export const dateStyleExample = (v: "auto" | "24h" | "12h", sample: Date) =>
  new Intl.DateTimeFormat(intlLocale() ?? (v === "24h" ? "en-GB" : v === "12h" ? "en-US" : []), { day: "numeric", month: "long", year: "numeric", hour: "numeric", minute: "2-digit", ...(v === "24h" ? { hourCycle: "h23" as const } : v === "12h" ? { hourCycle: "h12" as const } : {}) }).format(sample);
