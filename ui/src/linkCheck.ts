import { plainAddress } from "./bidi.ts";
import { t } from "./i18n.ts";
import { unwrapLink } from "./linkUnwrap.ts";

// SECURITY RULE: this check must never make a network request: no fetch, no XMLHttpRequest, no following redirects,
// no DNS. Asking where a link goes would confirm to the sender that the message was read, give away the reader's IP
// address, use up one-time links, register as a click in Safe Links or Proofpoint, and can reach the local network.
// Links rewritten by mail security services are decoded offline from their own text (linkUnwrap.ts).

/** Links that go somewhere other than they say: the usual way phishing hides its destination. */
/** `n`: its number, shown beside it in the message and in the banner. `href`: where it goes; the link in the message has lost it. */
export interface LinkIssue { n: number; text: string; to: string; reason: string; href: string }
/** A link that goes through a security service whose links cannot be read offline: worth a word, not a warning. */
export interface LinkNote { service: string }
/** What the check makes of one link: why it is suspect, the hover text, or the service that hides its address. */
export interface LinkVerdict { reason?: string; to?: string; title?: string; opaque?: string }

const SECOND_LEVEL = new Set(["co", "com", "org", "net", "gov", "ac", "edu", "ne", "or"]);
const registrable = (host: string) => { const p = host.split("."); const n = p.length >= 3 && p[p.length - 1]!.length === 2 && SECOND_LEVEL.has(p[p.length - 2]!) ? 3 : 2; return p.slice(-n).join("."); };
const TEXT_URL = /^(?:https?:\/\/)?(?:www\.)?([a-z0-9-]+(?:\.[a-z0-9-]+)+)(?::\d+)?(?:[/?#].*)?$/i;
const bare = (host: string) => host.toLowerCase().replace(/^www\./, "");

/** The site a link's text names, if it names one; a wrapped address written out as text counts as where it goes. */
function shownHost(text: string): string | undefined {
  const shown = text.match(TEXT_URL)?.[1];
  if (!shown) return undefined;
  const w = unwrapLink(/^https?:\/\//i.test(text) ? text : `https://${text}`);
  if (w.via.length && !w.opaque && !w.broken) { try { return bare(new URL(w.url).hostname); } catch { /* fall through */ } }
  return bare(shown);
}

/** Where a link leads, read as the page the mail is shown in reads it; null when it is no address. As it is written first:
 *  against an https base, an https address without its two slashes ("https:/site") would be read as a path on that base,
 *  while the page opens the site. */
function addressOf(href: string): URL | null {
  for (const base of [undefined, "https://placeholder.invalid"]) { try { return new URL(href, base); } catch { /* not without a base */ } }
  return null;
}

/** One link, its href as written and its text as shown. null: not a web link, nothing to say. */
export function checkLink(href: string, text: string): LinkVerdict | null {
  const u = addressOf(href);
  if (!u || !/^https?:$/.test(u.protocol) || u.hostname === "placeholder.invalid") return null;
  const w = unwrapLink(href.trim());
  const via = w.via[w.via.length - 1] ?? "";
  if (w.broken) {
    const reason = t("The link goes through {service}, but the address inside it is not a normal web address.", { service: via });
    return { reason, to: w.url.length > 60 ? `${w.url.slice(0, 60)}…` : w.url, title: reason }; // what is inside, not the wrapper
  }
  let real: URL;
  try { real = w.opaque ? u : new URL(w.url); } catch { real = u; }
  const host = bare(real.hostname);
  let reason = "";
  const shown = w.opaque ? undefined : shownHost(text); // the text cannot be compared with an address we cannot see
  if (shown && registrable(shown) !== registrable(host)) reason = t("The link says {shown} but goes to {host}.", { shown, host });
  else if (real.username) reason = t("The address hides its real destination ({host}) behind a user name.", { host });
  else if (/^\d{1,3}(\.\d{1,3}){3}$/.test(host) || host.includes(":")) reason = t("The link goes to a numeric address ({host}), not a named site.", { host });
  else if (host.split(".").some((l) => l.startsWith("xn--"))) reason = t("The link goes to {host}, which uses unusual characters that can imitate another name.", { host });
  if (reason) return { reason, to: host, title: reason, ...(w.opaque ? { opaque: w.opaque } : {}) };
  if (w.opaque) return { opaque: w.opaque };
  if (w.via.length) return { title: t("Goes to {url} (the link passes through {service})", { url: w.url, service: via }) };
  return null;
}

/**
 * The message with its links checked. A suspect link loses its address, so that nothing done to it in the message opens
 * it (a click with any button, the keyboard, its menu, a drag); it keeps its number, and the banner above the message
 * opens it after a question.
 */
export function analyzeLinks(html: string): { html: string; issues: LinkIssue[]; notes: LinkNote[] } {
  if (!/<a[\s/>]/i.test(html)) return { html, issues: [], notes: [] }; // no links at all: skip parsing the whole body
  const doc = new DOMParser().parseFromString(html, "text/html");
  const issues = new Map<string, LinkIssue>(); // the same words to the same place are one
  const services = new Set<string>();
  let changed = false;
  for (const a of Array.from(doc.querySelectorAll("a[href]"))) {
    const text = (a.textContent ?? "").trim().replace(/\s+/g, " ");
    const written = a.getAttribute("href")!;
    const v = checkLink(written, text);
    if (!v) continue;
    if (v.opaque) services.add(v.opaque);
    if (v.title) { a.setAttribute("title", v.title); changed = true; }
    if (v.reason) {
      a.setAttribute("data-ncmail-warn", v.reason);
      const href = addressOf(written)!.href, key = `${text}|${href}`;
      const issue = issues.get(key) ?? { n: issues.size + 1, text: plainAddress(text).slice(0, 80), to: v.to!, reason: v.reason, href };
      issues.set(key, issue);
      a.setAttribute("data-ncmail-link", String(issue.n));
      a.removeAttribute("href");
    }
  }
  return { html: changed ? doc.body.innerHTML : html, issues: [...issues.values()], notes: Array.from(services, (service) => ({ service })) };
}
