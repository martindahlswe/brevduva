import { test } from "node:test";
import assert from "node:assert/strict";
import { analyzeLinks, checkLink } from "../src/linkCheck.ts";
import { unwrapLink } from "../src/linkUnwrap.ts";

/** Links rewritten by mail security services: decoded offline, then checked like any other link. */

const enc = encodeURIComponent;
const b64url = (s: string) => Buffer.from(s, "utf8").toString("base64url");
// sample wrapped links, built here in each service's shape (no real mail)
const safelinks = (u: string, region = "eur02") => `https://${region}.safelinks.protection.outlook.com/?url=${enc(u)}&data=05%7C02%7Cx%40example.test%7Cabc%7C0&sdata=AbC%2Bd%3D&reserved=0`;
const ppV2 = (u: string) => `https://urldefense.proofpoint.com/v2/url?u=${enc(u).replace(/%/g, "-").replace(/\//g, "_")}&d=DwMFaQ&c=abc&r=def&m=ghi&s=jkl&e=`;
const barracuda = (u: string) => `https://linkprotect.cudasvc.com/url?a=${enc(u)}&c=E,1,AbCdEf,&typo=1`;
const cisco = (u: string) => `https://secure-web.cisco.com/1IhMDvC_ap7q0pHdJYlUMs2eLayIaSowon_3Qb8bMIgAO/${enc(u)}`;
const fireeye = (u: string) => `https://protect2.fireeye.com/v1/url?k=00bf92e9-5f24adeb-00beb0cd-0cc47aa88f82-a1f32e4f84d91cbe&q=1&e=221919da-9d68-429a-a70e-9d8d836ca107&u=${enc(u)}`;
const google = (u: string) => `https://www.google.com/url?q=${enc(u)}&sa=D&source=editors&ust=1&usg=AOvVaw0`;

test("each service's wrapped links are decoded to where they go", () => {
  const to = "https://www.iver.se/kontakt?a=1&b=2";
  for (const [wrapped, service] of [
    [safelinks(to), "Microsoft Defender Safe Links"],
    [safelinks(to, "gcc02").replace("protection.outlook.com", "protection.office365.us"), "Microsoft Defender Safe Links"],
    [ppV2(to), "Proofpoint URL Defense"],
    [`https://urldefense.proofpoint.com/v1/url?u=${enc(to)}&k=abc%3D%0A&r=x&m=y&s=z`, "Proofpoint URL Defense"],
    [barracuda(to), "Barracuda Link Protection"],
    [cisco(to), "Cisco Secure Email"],
    [fireeye(to), "Trellix (FireEye)"],
    [google(to), "Google"],
  ] as const) assert.deepEqual(unwrapLink(wrapped), { url: to, via: [service] }, wrapped);
});

test("Proofpoint v3: the kept characters go back in place of * and **X runs", () => {
  // "*" takes one kept character, "**A" a run of two, "**B" three
  const v3 = `https://urldefense.com/v3/__https://www.iver.se/s?q=a*b**Ac**Bd__;${b64url("&+=åäö")}!!AbCdEfGh!Ij_kLmNo$`;
  assert.deepEqual(unwrapLink(v3), { url: "https://www.iver.se/s?q=a&b+=cåäöd", via: ["Proofpoint URL Defense"] });
  // nothing replaced: no kept characters
  assert.equal(unwrapLink("https://urldefense.com/v3/__https://www.iver.se/__;!!AbC!dEf$").url, "https://www.iver.se/");
  // a single slash after the scheme gets its second slash back; percent-escapes are decoded
  assert.equal(unwrapLink("https://urldefense.com/v3/__https:/www.iver.se/a%20b__;!!AbC!dEf$").url, "https://www.iver.se/a b");
  // the shape of the urldefense.us test in Palo Alto Cortex XSOAR's FormatURLApiModule
  assert.equal(unwrapLink("https://urldefense.us/v3/__https://google.com:443/search?q=a*test&gs=ps__;Kw!-612Flbf0JvQ3kNJkRi5Jg!Ue6tQudNKaShHg93trcdjqDP8se2ySE65jyCIe2K1D_uNjZ1Lnf6YLQERujngZv9UWf66ujQIQ$").url,
    "https://google.com:443/search?q=a+test&gs=ps");
});

test("wrappers inside wrappers are decoded up to three layers", () => {
  const to = "https://www.iver.se/";
  assert.deepEqual(unwrapLink(safelinks(ppV2(to))), { url: to, via: ["Microsoft Defender Safe Links", "Proofpoint URL Defense"] });
  assert.deepEqual(unwrapLink(google(barracuda(cisco(to)))).via, ["Google", "Barracuda Link Protection", "Cisco Secure Email"]);
  assert.equal(unwrapLink(google(barracuda(cisco(to)))).url, to);
  // a fourth layer is left as it is: the check then sees the wrapper's own host
  assert.equal(new URL(unwrapLink(safelinks(google(barracuda(cisco(to))))).url).hostname, "secure-web.cisco.com");
});

test("other addresses at a wrapper's host are ordinary links", () => {
  for (const u of ["https://www.google.com/search?q=iver", "https://linkprotect.cudasvc.com/", "https://secure-web.cisco.com/", "https://urldefense.com/", "https://www.iver.se/url?q=https://evil.test/"])
    assert.deepEqual(unwrapLink(u), { url: u, via: [] }, u);
});

test("a matching wrapped link has no warning, and its hover shows where it goes", () => {
  for (const wrapped of [ppV2("https://www.iver.se/om-oss"), safelinks("https://iver.se/"), cisco("https://www.iver.se/")]) {
    const v = checkLink(wrapped, "www.iver.se");
    assert.equal(v?.reason, undefined, wrapped);
    assert.match(v?.title ?? "", /^Goes to https:\/\/(www\.)?iver\.se\/.* \(the link passes through /);
  }
  // link text that is itself the wrapped address (Cisco can rewrite the text too)
  const c = cisco("https://www.iver.se/");
  assert.equal(checkLink(c, c)?.reason, undefined);
});

test("a wrapped link that goes elsewhere names the real destination, not the wrapper", () => {
  for (const wrapped of [ppV2("https://login.evil.test/iver"), safelinks("https://login.evil.test/"), barracuda("https://login.evil.test/"), fireeye("https://login.evil.test/"), google("https://login.evil.test/"),
    `https://urldefense.com/v3/__https://login.evil.test/x__;!!AbC!dEf$`]) {
    const v = checkLink(wrapped, "www.iver.se");
    assert.equal(v?.to, "login.evil.test", wrapped);
    assert.equal(v?.reason, "The link says iver.se but goes to login.evil.test.");
  }
  // the other checks run on the decoded address too
  assert.match(checkLink(safelinks("https://10.0.0.5/admin"), "Admin")?.reason ?? "", /numeric address \(10\.0\.0\.5\)/);
  assert.match(checkLink(ppV2("https://www.iver.se@evil.test/"), "Click")?.reason ?? "", /behind a user name/);
  assert.match(checkLink(barracuda("https://xn--ivr-9la.se/"), "Click")?.reason ?? "", /unusual characters/);
});

test("a wrapper hiding something that is not a web address keeps a warning", () => {
  for (const wrapped of [
    safelinks("javascript:alert(1)"), safelinks("file:///etc/passwd"), safelinks("not a url"),
    `https://urldefense.com/v3/__https://www.iver.se/*__;!!AbC!dEf$`, // a "*" with nothing kept for it
    `https://urldefense.com/v3/__https://www.iver.se/**A__;${b64url("&")}!!AbC!dEf$`, // a run longer than what is kept
    `https://urldefense.com/v3/__https://www.iver.se/*__;$$$$!!AbC!dEf$`, // not base64
    "https://urldefense.com/v3/__https://www.iver.se/", // cut short
    "https://urldefense.proofpoint.com/v2/url?d=x", // no address
  ]) {
    const v = checkLink(wrapped, "www.iver.se");
    assert.match(v?.reason ?? "", /^The link goes through .+, but the address inside it is not a normal web address\.$/, wrapped);
  }
});

test("Mimecast and Sophos links get a quiet note instead of a mismatch warning", () => {
  for (const [u, service] of [
    ["https://protect-eu.mimecast.com/s/AbCdEfGhIjKlMn?domain=iver.se", "Mimecast"],
    ["https://protect-au.mimecast.com/s/x", "Mimecast"],
    ["https://url.uk.m.mimecastprotect.com/s/AbCdEf?domain=iver.se", "Mimecast"],
    ["https://eu-central-1.protection.sophos.com?d=iver.se&u=aHR0cHM6Ly93d3cuaXZlci5zZQ==&i=x&t=y&h=z", "Sophos"],
  ] as const) assert.deepEqual(checkLink(u, "www.iver.se"), { opaque: service }, u);
  // a decodable wrapper around an opaque one
  assert.deepEqual(checkLink(safelinks("https://protect-eu.mimecast.com/s/AbC"), "www.iver.se"), { opaque: "Mimecast" });
  // the other checks still apply to what can be seen
  assert.match(checkLink("https://user@protect-eu.mimecast.com/s/AbC", "www.iver.se")?.reason ?? "", /behind a user name/);
  // look-alike hosts are not wrappers
  assert.match(checkLink("https://protect-eu.mimecast.com.evil.test/s/x", "www.iver.se")?.reason ?? "", /goes to protect-eu\.mimecast\.com\.evil\.test/);
  assert.match(checkLink("https://evilsafelinks.protection.outlook.com.evil.test/?url=https%3A%2F%2Fwww.iver.se", "www.iver.se")?.reason ?? "", /goes to evilsafelinks/);
});

test("plain links are checked as before", () => {
  assert.equal(checkLink("https://www.iver.se/", "www.iver.se"), null);
  assert.equal(checkLink("https://www.iver.se/", "Read more"), null);
  assert.equal(checkLink("mailto:a@iver.se", "a@iver.se"), null);
  assert.equal(checkLink("/relative", "x"), null);
  assert.equal(checkLink("https://evil.test/", "www.iver.se")?.reason, "The link says iver.se but goes to evil.test.");
  // however many slashes the address is written with, it is checked as the site it opens
  for (const scheme of ["https:", "https:/", "https:\\", "https:///", "HTTPS:/", " https:/", "http:/"]) {
    assert.equal(checkLink(`${scheme}evil.test/`, "www.iver.se")?.reason, "The link says iver.se but goes to evil.test.", scheme);
    assert.equal(checkLink(`${scheme}www.iver.se/`, "www.iver.se"), null, scheme);
  }
  assert.match(checkLink("https:/www.iver.se@evil.test/", "Open")?.reason ?? "", /behind a user name/);
  assert.match(checkLink("https:10.0.0.5/", "Open")?.reason ?? "", /numeric address/);
  assert.match(checkLink("//evil.test/", "www.iver.se")?.reason ?? "", /goes to evil\.test/);
});

/** A small stand-in for the browser's DOMParser: enough for <a href="…">text</a>. */
class FakeDOMParser {
  parseFromString(html: string) {
    const parts: (string | { href: string | null; text: string; attrs: Record<string, string> })[] = [];
    let last = 0;
    for (const m of html.matchAll(/<a href="([^"]*)">([^<]*)<\/a>/g)) {
      parts.push(html.slice(last, m.index), { href: m[1]!.replace(/&amp;/g, "&"), text: m[2]!, attrs: {} });
      last = m.index! + m[0].length;
    }
    parts.push(html.slice(last));
    const anchors = parts.filter((p) => typeof p !== "string").map((p) => ({
      textContent: p.text,
      getAttribute: (n: string) => (n === "href" ? p.href : p.attrs[n] ?? null),
      setAttribute: (n: string, v: string) => { p.attrs[n] = v; },
      removeAttribute: () => { p.href = null; }, // only ever the href
    }));
    return {
      querySelectorAll: () => anchors,
      body: { get innerHTML() { return parts.map((p) => (typeof p === "string" ? p : `<a${p.href == null ? "" : ` href="${p.href}"`}${Object.entries(p.attrs).map(([k, v]) => ` ${k}="${v}"`).join("")}>${p.text}</a>`)).join(""); } },
    };
  }
}

test("the check never goes on the network", () => {
  const g = globalThis as Record<string, unknown>;
  const saved = { fetch: g.fetch, XMLHttpRequest: g.XMLHttpRequest, DOMParser: g.DOMParser };
  let calls = 0;
  g.fetch = () => { calls++; throw new Error("the link check must never fetch"); };
  g.XMLHttpRequest = class { constructor() { calls++; throw new Error("the link check must never use XMLHttpRequest"); } };
  g.DOMParser = FakeDOMParser;
  try {
    const html = [ppV2("https://www.iver.se/"), safelinks("https://login.evil.test/"), "https://protect-eu.mimecast.com/s/AbC", safelinks("javascript:alert(1)"), "https://www.iver.se/"]
      .map((h) => `<p><a href="${h.replace(/&/g, "&amp;")}">www.iver.se</a></p>`).join("");
    const r = analyzeLinks(html);
    assert.equal(calls, 0);
    assert.deepEqual(r.issues.map((i) => i.to), ["login.evil.test", "javascript:alert(1)"]);
    assert.deepEqual(r.notes, [{ service: "Mimecast" }]);
    assert.match(r.html, /title="Goes to https:\/\/www\.iver\.se\/ \(the link passes through Proofpoint URL Defense\)"/);
    assert.match(r.html, /data-ncmail-warn="The link says iver\.se but goes to login\.evil\.test\."/);
  } finally {
    Object.assign(g, saved);
  }
});
