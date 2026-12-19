/**
 * Links rewritten by mail security services ("link wrappers"): read where they really go from the link itself.
 *
 * SECURITY RULE: nothing here, and nothing in the link check that uses it (linkCheck.ts), may ever make a network
 * request: no fetch, no XMLHttpRequest, no following redirects, no DNS lookups, no loading anything. Asking a wrapper
 * or the destination where a link goes would tell the sender the message was read, give away the reader's IP address,
 * use up one-time links (password resets, sign-ins), count as a click in Safe Links or Proofpoint (and can get the
 * reader reported or blocked), and can reach machines on the reader's own network. Everything is decoded offline from
 * the text of the link; a wrapper we cannot decode that way is named as such, never asked. ui/test/linkCheck.test.ts
 * fails if the check calls fetch or XMLHttpRequest.
 */

/** The decoded link: where it goes, through which services (outermost first), and how the decoding ended. */
export interface Unwrapped {
  /** the real destination, or the wrapper's own address when it cannot be decoded */
  url: string;
  /** the services the link went through, outermost first; empty for a link that is not wrapped */
  via: string[];
  /** set when the innermost wrapper cannot be decoded offline: its service name */
  opaque?: string;
  /** set when a wrapper was decoded but what was inside is not a usable http(s) address */
  broken?: boolean;
}

/** Wrappers inside wrappers (a message forwarded between two organisations) are decoded this many layers deep. */
export const MAX_LAYERS = 3;

/** Python's urllib.parse.unquote: %XX runs decoded as UTF-8, anything that is not a valid sequence left as it is. */
function unquote(s: string): string {
  return s.replace(/(?:%[0-9a-f]{2})+/gi, (run) => { try { return decodeURIComponent(run); } catch { return run; } });
}

/** The HTML entities Proofpoint v1/v2 leave in the decoded address (their decoder runs html.unescape on it). */
function unescapeHtml(s: string): string {
  const named: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };
  return s.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (all, e: string) => {
    if (e[0] === "#") { const n = e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10); return n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : all; }
    return named[e.toLowerCase()] ?? all;
  });
}

/** A query parameter as written, before the form decoding URLSearchParams does ('+' stays '+'). */
function rawParam(raw: string, name: string): string | null {
  const m = new RegExp(`[?&]${name}=([^&#]*)`).exec(raw);
  return m ? m[1]! : null;
}

class Malformed extends Error {}

/**
 * Proofpoint URL Defense v3, https://urldefense.com/v3/__<url>__;<base64url>!<signature>$
 * Characters Proofpoint would not leave in the address are replaced by "*" (one character) or "**X" (a run of 2 to 65,
 * X counting from "A" = 2 through "_" = 65) and kept, in order, base64url-encoded UTF-8 after "__;". Written from the
 * algorithm in Proofpoint's own decoder, urldecoder.py 3.0.1 (Eric Van Cleve, Proofpoint), linked from
 * https://help.proofpoint.com/Threat_Insight_Dashboard/Concepts/How_do_I_decode_a_rewritten_URL%3F
 */
const V3_RUNS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
function proofpointV3(raw: string): string {
  const m = /\/v3\/__(.+?)__;(.*?)!/.exec(raw);
  if (!m) throw new Malformed();
  // a scheme followed by one slash ("https:/example.com") gets its second slash back, as Proofpoint's decoder does
  const url = unquote(m[1]!.replace(/^([a-z0-9+.-]+:\/)(?=[^/])/i, "$1/"));
  let kept: string[];
  try {
    const b64 = m[2]!.replace(/-/g, "+").replace(/_/g, "/");
    const bin = atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4));
    kept = Array.from(new TextDecoder("utf-8", { fatal: true }).decode(Uint8Array.from(bin, (c) => c.charCodeAt(0))));
  } catch { throw new Malformed(); }
  let at = 0;
  return url.replace(/\*(\*.)?/g, (_tok, run: string | undefined) => {
    const n = run ? V3_RUNS.indexOf(run[1]!) + 2 : 1;
    if (n < 1 || (run && n < 2) || at + n > kept.length) throw new Malformed();
    const s = kept.slice(at, at + n).join("");
    at += n;
    return s;
  });
}

interface Wrapper {
  name: string;
  host: RegExp;
  /** the wrapped address, null when this address at the wrapper's host is not a wrapped link; throws Malformed */
  decode?: (u: URL, raw: string) => string | null;
}

/**
 * The wrappers, matched by domain family (regional and numbered hosts included). Each format was checked against the
 * source named beside it; a service whose links could not be checked is left out rather than guessed.
 */
const WRAPPERS: Wrapper[] = [
  {
    // Microsoft Defender for Office 365 Safe Links: https://<region>.safelinks.protection.outlook.com/?url=<encoded>&data=…
    // (https://learn.microsoft.com/defender-office-365/safe-links-about for the hosts; the url= parameter as decoded by
    // Palo Alto Cortex XSOAR's FormatURLApiModule, github.com/demisto/content, Packs/ApiModules/Scripts/FormatURLApiModule,
    // which also covers the US government cloud, safelinks.protection.office365.us)
    name: "Microsoft Defender Safe Links",
    host: /(^|\.)safelinks\.protection\.(outlook\.com|office365\.us)$/,
    decode: (u) => u.searchParams.get("url"),
  },
  {
    // Proofpoint URL Defense v1, v2 and v3, on urldefense.proofpoint.com, urldefense.com and urldefense.us
    // (Proofpoint's urldecoder.py, see proofpointV3; urldefense.us as in the XSOAR module above)
    name: "Proofpoint URL Defense",
    host: /^urldefense\.(proofpoint\.com|com|us)$/,
    decode: (u, raw) => {
      const v = /^\/(v[0-9])\//.exec(u.pathname)?.[1];
      if (v === "v3") return proofpointV3(raw);
      if (v !== "v1" && v !== "v2") return null;
      const p = rawParam(raw, "u");
      if (p === null) throw new Malformed();
      // v1: percent-encoded; v2: the same with "-" for "%" and "_" for "/"
      return unescapeHtml(unquote(v === "v2" ? p.replace(/-/g, "%").replace(/_/g, "/") : p));
    },
  },
  {
    // Barracuda Link Protection: https://linkprotect.cudasvc.com/url?a=<encoded>&c=…
    // (as decoded by urlhaus-filter's src/clean_url.js, github.com/curbengh/urlhaus-filter, and listed as a
    // redirector in Apache SpamAssassin's rules/25_url_redirectors.cf)
    name: "Barracuda Link Protection",
    host: /(^|\.)cudasvc\.com$/,
    decode: (u) => (u.pathname === "/url" ? u.searchParams.get("a") : null),
  },
  {
    // Cisco Secure Email (ESA) URL rewriting: https://secure-web.cisco.com/<token>/<percent-encoded url>, as shown in
    // Cisco's own tech note 218170, "Understand the URL Defang and Redirect Actions" (cisco.com/c/en/us/support/docs/
    // security/secure-email-gateway/218170-understand-the-url-defang-and-redirect-a.html)
    name: "Cisco Secure Email",
    host: /(^|\.)secure-web\.cisco\.com$/,
    decode: (u) => {
      const last = u.pathname.split("/").filter(Boolean);
      return last.length >= 2 && /^https?(%3A|:)/i.test(last[last.length - 1]!) ? unquote(last[last.length - 1]!) : null;
    },
  },
  {
    // Trellix (formerly FireEye) Email Security: https://protect2.fireeye.com/v1/url?k=…&q=…&e=…&u=<encoded>
    // (as decoded, with a test of this shape, by the XSOAR module above)
    name: "Trellix (FireEye)",
    host: /^protect\d*\.fireeye\.com$/,
    decode: (u) => u.searchParams.get("u"),
  },
  {
    // Google's redirect, used by Gmail and Google Docs: https://www.google.com/url?q=<encoded>&sa=…
    // (as decoded by urlhaus-filter's clean_url.js and listed in SpamAssassin's 25_url_redirectors.cf)
    name: "Google",
    host: /^(www\.)?google\.com$/,
    decode: (u) => (u.pathname === "/url" ? u.searchParams.get("q") ?? u.searchParams.get("url") : null),
  },
  // Opaque: the destination is kept by the service and found only by asking it, which the rule above forbids.
  // Mimecast URL Protect (protect-<region>.mimecast.com/s/<token>, url.<region>.mimecastprotect.com): decoding needs
  // Mimecast's own API (integrations.mimecast.com, "Decode URL"). Sophos Email (<region>.protection.sophos.com): only a
  // domain hint, d=, is readable, as in urlhaus-filter's clean_url.js, and that is not the address itself.
  { name: "Mimecast", host: /^protect[a-z0-9-]*\.mimecast\.com$|(^|\.)mimecastprotect\.com$/ },
  { name: "Sophos", host: /(^|\.)protection\.sophos\.com$/ },
];

const isWeb = (s: string): boolean => { try { return /^https?:$/.test(new URL(s).protocol); } catch { return false; } };

/** Where an http(s) link really goes, decoded from the link alone (see the rule at the top: never by asking). */
export function unwrapLink(href: string): Unwrapped {
  let cur = href;
  const via: string[] = [];
  for (let layer = 0; layer < MAX_LAYERS; layer++) {
    let u: URL;
    try { u = new URL(cur); } catch { return { url: cur, via, broken: via.length > 0 }; }
    if (!/^https?:$/.test(u.protocol)) return { url: cur, via, broken: via.length > 0 };
    const w = WRAPPERS.find((x) => x.host.test(u.hostname.toLowerCase()));
    if (!w) return { url: cur, via };
    if (!w.decode) return { url: cur, via: [...via, w.name], opaque: w.name };
    let next: string | null;
    try { next = w.decode(u, cur); } catch { return { url: cur, via: [...via, w.name], broken: true }; }
    if (next === null) return { url: cur, via };
    via.push(w.name);
    cur = next.trim();
    if (!isWeb(cur)) return { url: cur, via, broken: true };
  }
  return { url: cur, via };
}
