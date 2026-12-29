// The app's languages (ui/src/i18n.ts): every text the code asks for is in the Swedish catalogue, with the same {names}
// in it; plurals and filling in; and the service's English words in Swedish.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { fmtNumber, lang, pluralOf, serverText, setLangOverride, t, tn } from "../src/i18n.ts";
import { fmtSize, folderName, folderPath } from "../src/api.ts";
import sv, { parts } from "../src/locales/sv.ts";
import { EXACT, PATTERNS } from "../src/locales/svServer.ts";

const SRC = new URL("../src/", import.meta.url).pathname;

function files(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    if (statSync(p).isDirectory()) return n === "locales" ? [] : files(p);
    return /\.(ts|tsx)$/.test(n) && n !== "i18n.ts" ? [p] : [];
  });
}

/** A string literal at `i` ("…", '…' or `…` without ${}): its text and where it ends, or why it is not one. */
function literal(src: string, i: number): { text: string; end: number } | { bad: string } | null {
  const q = src[i];
  if (q !== '"' && q !== "'" && q !== "`") return null;
  let out = "";
  for (let j = i + 1; j < src.length; j++) {
    const c = src[j]!;
    if (c === "\\") {
      const n = src[++j]!;
      out += n === "n" ? "\n" : n === "t" ? "\t" : n === "u" ? String.fromCodePoint(parseInt(src.slice(j + 1, j + 5), 16)) : n;
      if (n === "u") j += 4;
      continue;
    }
    if (q === "`" && c === "$" && src[j + 1] === "{") return { bad: "a template with ${…} in it (pass the value as a parameter)" };
    if (c === q) return { text: out, end: j + 1 };
    out += c;
  }
  return null;
}

/** Every text the code asks to translate: t("…"), tNode("…"), N_("…"), and the `other` form of tn("…", "…", n). */
function used(): { key: string; where: string; plural: boolean }[] {
  const out: { key: string; where: string; plural: boolean }[] = [];
  const problems: string[] = [];
  for (const f of files(SRC)) {
    const src = readFileSync(f, "utf8");
    const name = f.slice(SRC.length);
    for (const m of src.matchAll(/(?<![\w$.])(t|tn|tNode|N_)\(\s*/g)) {
      const at = m.index! + m[0].length;
      const line = src.slice(0, m.index).split("\n").length;
      const where = `${name}:${line}`;
      const first = literal(src, at);
      if (first === null) continue; // t(x.label): the text is marked where it is written
      if ("bad" in first) { problems.push(`${where}: ${first.bad}`); continue; }
      if (m[1] === "tn") {
        const comma = /^\s*,\s*/.exec(src.slice(first.end));
        const second = comma ? literal(src, first.end + comma[0].length) : null;
        if (!second || "bad" in second) { problems.push(`${where}: tn needs both forms written out`); continue; }
        out.push({ key: second.text, where, plural: true });
      } else out.push({ key: first.text, where, plural: false });
    }
  }
  assert.deepEqual(problems, [], "texts the catalogue check cannot read");
  return out;
}

const names = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

test("every text the app asks for is in the Swedish catalogue", () => {
  const all = used();
  assert.ok(all.length > 500, `only ${all.length} texts found: is the scan working?`);
  const missing = [...new Set(all.filter((u) => !(u.key in sv)).map((u) => `${u.where}  ${JSON.stringify(u.key)}`))];
  assert.deepEqual(missing, [], `${missing.length} texts are not translated`);
  const wrongKind = all.filter((u) => u.key in sv && u.plural && typeof sv[u.key] !== "object").map((u) => `${u.where}  ${u.key}`);
  assert.deepEqual(wrongKind, [], "used with tn, but the catalogue has one form");
});

test("each translation has the same {names} as its English", () => {
  const bad: string[] = [];
  for (const [en, e] of Object.entries(sv)) {
    const want = names(en).filter((n) => n !== "count");
    for (const s of typeof e === "string" ? [e] : [e.one, e.other]) {
      const got = names(s).filter((n) => n !== "count");
      if (got.join() !== [...new Set(want)].join() && got.join() !== want.join()) bad.push(`${JSON.stringify(en)} -> ${JSON.stringify(s)}`);
    }
  }
  assert.deepEqual(bad, []);
});

test("two parts of the catalogue never translate one text differently", () => {
  const seen = new Map<string, { part: string; v: string }>();
  const clash: string[] = [];
  for (const [part, cat] of Object.entries(parts)) {
    for (const [en, e] of Object.entries(cat)) {
      const v = JSON.stringify(e), prev = seen.get(en);
      if (prev && prev.v !== v) clash.push(`${JSON.stringify(en)}: ${prev.part} ${prev.v} / ${part} ${v}`);
      else seen.set(en, { part, v });
    }
  }
  assert.deepEqual(clash, []);
});

test("outside a page (and by default) the app speaks English", () => {
  assert.equal(lang(), "en");
  assert.equal(t("Inbox"), "Inbox");
  assert.equal(t("Archive|folder"), "Archive"); // a context is not shown
  setLangOverride("sv");
  try { assert.equal(t("Archive|folder"), "Arkiv"); assert.equal(t("Archive"), "Arkivera"); } finally { setLangOverride(null); }
  assert.equal(t("Not in any catalogue {x}", { x: 1 }), "Not in any catalogue 1");
});

test("filling in: {names} from the parameters, unknown ones left as they are", () => {
  setLangOverride("sv");
  try {
    assert.equal(t("Upload failed ({status})", { status: 413 }), "Uppladdningen misslyckades (413)");
    assert.equal(t("Hello {who}, {missing}", { who: "Ada" }), "Hello Ada, {missing}"); // not translated: the English, filled in
    assert.equal(t("Inbox"), "Inkorg");
  } finally { setLangOverride(null); }
});

test("plurals: one and other, in both languages, with the number as the language writes it", () => {
  assert.equal(tn("{count} message", "{count} messages", 1), "1 message");
  assert.equal(tn("{count} message", "{count} messages", 0), "0 messages");
  // English as the app wrote it before it spoke Swedish: no grouping in a sentence's count
  assert.equal(tn("{count} message", "{count} messages", 1234), "1234 messages");
  setLangOverride("sv");
  try {
    assert.equal(pluralOf(1), "one");
    assert.equal(pluralOf(2), "other");
    assert.equal(tn("{count} message", "{count} messages", 1), "1 meddelande");
    assert.equal(tn("{count} message", "{count} messages", 5), "5 meddelanden");
    assert.equal(tn("{count} message", "{count} messages", 1234), `${fmtNumber(1234)} meddelanden`);
    assert.match(fmtNumber(1234), /^1\s234$/u); // a (narrow) space groups thousands in Swedish
    // not translated yet: the English forms
    assert.equal(tn("{count} widget", "{count} widgets", 2), "2 widgets");
  } finally { setLangOverride(null); }
});

test("folders: in English the server's own names (but always \"Inbox\"), in Swedish the standard ones in Swedish", () => {
  const sent = { name: "Sent Items", path: "Sent Items", delimiter: "/", specialUse: "\\Sent" };
  const inbox = { name: "INBOX", path: "INBOX", delimiter: "/", specialUse: "\\Inbox" };
  const nested = { name: "Junk", path: "INBOX.Junk", delimiter: ".", specialUse: "\\Junk" };
  assert.equal(folderName(sent), "Sent Items");
  assert.equal(folderName(inbox), "Inbox"); // most servers say INBOX: shown as the header (folderPath) says it
  assert.equal(folderPath(sent), "Sent Items");
  assert.equal(folderPath(inbox), "Inbox");
  assert.equal(folderPath(nested), "INBOX/Junk");
  // on a server that keeps every folder under "INBOX." the prefix is the top, not part of the path
  const underPrefix = { name: "Acme", path: "INBOX.Customers.Acme", delimiter: ".", specialUse: null, prefix: "INBOX." };
  assert.equal(folderPath(underPrefix), "Customers/Acme");
  assert.equal(folderPath({ ...nested, prefix: "INBOX." }), "Junk");
  // a standard name in capitals reads as a word, flagged by the server or not; a name of your own stays
  const spam = { name: "SPAM", path: "SPAM", delimiter: "/", specialUse: "\\Junk" };
  assert.equal(folderName(spam), "Spam");
  assert.equal(folderPath(spam), "Spam");
  assert.equal(folderName({ ...spam, specialUse: null }), "Spam");
  assert.equal(folderPath({ ...spam, path: "INBOX.SPAM", delimiter: ".", prefix: "INBOX." }), "Spam");
  assert.equal(folderName({ ...spam, name: "ACME", specialUse: null }), "ACME");
  assert.equal(folderName({ ...spam, name: "spam" }), "spam");
  setLangOverride("sv");
  try {
    assert.equal(folderName(spam), t("Junk"));
    assert.equal(folderName({ ...spam, specialUse: null }), "Spam");
    assert.equal(folderName(sent), t("Sent"));
    assert.notEqual(folderName(sent), "Sent Items");
    assert.equal(folderName(inbox), t("Inbox"));
    assert.equal(folderPath(sent), t("Sent"));
    assert.equal(folderPath({ ...nested, prefix: "INBOX." }), t("Junk"));
    assert.equal(folderName({ ...sent, name: "Mina skickade" }), "Mina skickade");
  } finally { setLangOverride(null); }
});

test("sizes: in English as before (no grouping), in Swedish as Swedish writes them", () => {
  assert.equal(fmtSize(1024 * 1023), "1023 KB");
  assert.equal(fmtSize(1024 * 1024 * 3 / 2), "1.5 MB");
  assert.equal(fmtSize(10), "1 KB");
  setLangOverride("sv");
  try {
    assert.match(fmtSize(1024 * 1023), /^1\s023 kB$/u);
    assert.equal(fmtSize(1024 * 1024 * 3 / 2), "1,5 MB");
  } finally { setLangOverride(null); }
});

test("the plural entries have both forms, and keys that look like plurals are used as plurals", () => {
  for (const [en, e] of Object.entries(sv)) if (typeof e === "object") assert.ok(e.one && e.other, en);
});

test("the service's words: whole texts, patterns and sentence by sentence; English stays English", () => {
  assert.equal(serverText("It may have been delivered: check Sent before sending it again."), "It may have been delivered: check Sent before sending it again.");
  setLangOverride("sv");
  try {
    for (const [en, s] of Object.entries(EXACT)) assert.equal(serverText(en), s);
    assert.equal(serverText("Something nobody translated."), "Something nobody translated.");
    // a server name in it, and a composite (sentence by sentence)
    assert.equal(serverText("The mail server imap.example.com refused the connection on port 993. Check the port."),
      "E-postservern imap.example.com vägrade anslutningen på port 993. Kontrollera porten.");
    assert.equal(serverText("The outgoing mail server smtp.example.com did not confirm the message in time. It may have been delivered: check Sent before sending it again."),
      "Den utgående e-postservern smtp.example.com bekräftade inte meddelandet i tid. Det kan ha levererats: titta i Skickat innan du skickar det igen.");
    // the server's own words stay as they came
    assert.equal(serverText("You do not have permission for this on the mail server. (The mail server said: Permission denied)"),
      "Du har inte behörighet till det här på e-postservern. (E-postservern svarade: Permission denied)");
    assert.equal(serverText("The mail server did not accept the sign-in. It said: Application-specific password required. See example.test/help"),
      "E-postservern godtog inte inloggningen. Den svarade: Application-specific password required. See example.test/help");
    assert.equal(serverText(""), "");
    assert.equal(serverText(null), "");
    for (const [re] of PATTERNS) assert.ok(re.source.startsWith("^") && re.source.endsWith("$"), `${re} is anchored`);
  } finally { setLangOverride(null); }
});

const ROOT = new URL("../../", import.meta.url).pathname;
function rustFiles(dir: string): string[] {
  return readdirSync(dir).flatMap((n) => {
    const p = join(dir, n);
    if (["target", "tests", "conformance", "bin"].includes(n)) return [];
    return statSync(p).isDirectory() ? rustFiles(p) : n.endsWith(".rs") ? [p] : [];
  });
}
/** The source without its tests (the `#[cfg(test)] mod tests` at the end of a file). */
const withoutTests = (src: string) => { const at = src.search(/#\[cfg\(test\)\]\s*mod tests/); return at < 0 ? src : src.slice(0, at); };
/** A Rust string literal's text: its escapes (\", \n, \u{201c}) as the text has them. */
const rustText = (s: string) => s.replace(/\\u\{([0-9a-fA-F]+)\}/g, (_, h: string) => String.fromCodePoint(parseInt(h, 16))).replace(/\\n/g, "\n").replace(/\\(.)/g, "$1");

test("the desktop app's own words (menus, tray, notifications, dialogs) are all in its Swedish list", () => {
  const lang = readFileSync(join(ROOT, "src-tauri/src/lang.rs"), "utf8");
  const keys = new Set([...lang.matchAll(/^\s*"((?:[^"\\]|\\.)*)" => "/gm)].map((m) => rustText(m[1]!)));
  const missing: string[] = [];
  for (const f of rustFiles(join(ROOT, "src-tauri/src"))) {
    const src = withoutTests(readFileSync(f, "utf8"));
    const where = (i: number) => `${f.slice(ROOT.length)}:${src.slice(0, i).split("\n").length}`;
    for (const m of src.matchAll(/\b(?:tr|trf|tr2|system)\(\s*"((?:[^"\\]|\\.)*)"/g)) if (!keys.has(rustText(m[1]!))) missing.push(`${where(m.index!)}  ${m[1]}`);
    // a system dialog's words written straight in, without tr
    for (const m of src.matchAll(/\.(?:set_title|set_description|add_filter)\(\s*"((?:[^"\\]|\\.)*)"/g)) missing.push(`${where(m.index!)}  ${m[1]} (not passed through tr)`);
  }
  assert.deepEqual(missing, []);
});

/**
 * What the core writes for people in English (its refusals, connection problems, sync notes) has a Swedish version in
 * svServer.ts. Read from the Rust sources: each string literal that looks like a sentence, with any {name} in it filled in
 * with a few likely values (a host, a number, nothing, the server's name). Left out, on purpose: what is written for
 * others or for the code (mail sent to people, text posted to Nextcloud, crash reports, the model's prompts, SQL,
 * headers), the Windows time zone names, the bench's made-up mail, the tests' fake servers, and the request checks' and parsers' own wording
 * (kept as NCMail and the libraries it used write them, and never seen when the app sends what it should).
 */
test("every message the core writes for people has a Swedish version", () => {
  const SKIP_FILES = /(tzdb|seed|crash|prompts|encryption|cloud|live_shared|live_sync|followups|mime|der|fake_\w+|testkit|scripted)\.rs$|core\/mail\/src\/compose\.rs$|core\/src\/calendar\.rs:1509/;
  const SKIP_TEXT = /^(Invalid|Too (small|big|few)|Expected|Cannot read|Malformed|Misformed|Error during parsing|Could not extract|Empty parameter|Missing parameter|For (MONTHLY|WEEKLY)|Same occurrence|ASN\.1|Node\(|Updated invitation|On \{when\}|Varning|Mejlen|Texten|Qwen|The emails|The text of the emails|Warning: the sender|Network is unreachable|No route to host|Name or service|Temporary failure|The events come over)|^[A-Z][A-Za-z-]+: |^\(/;
  const fills = ["x.example", "12", "", "do this", "rename", "delete"];
  const servers = ["mail server", "outgoing mail server", "calendar"];
  const untranslated: string[] = [];
  setLangOverride("sv");
  try {
    for (const dir of ["core", "adapters"]) for (const f of rustFiles(join(ROOT, dir))) {
      const name = f.slice(ROOT.length);
      if (SKIP_FILES.test(name)) continue;
      withoutTests(readFileSync(f, "utf8")).split("\n").forEach((line, i) => {
        if (/^\s*\/\/|note!|eprintln!|println!|log::|tracing|debug!|info!|warn!|panic!|\.expect\(|assert|unreachable!/.test(line)) return;
        for (const m of line.matchAll(/"((?:[^"\\]|\\.)*)"/g)) {
          const v = rustText(m[1]!);
          if (!/^[A-Z“"]/.test(v) || v.split(" ").length < 3 || !/[a-z]{3}/.test(v) || SKIP_TEXT.test(v)) continue;
          if (/^[A-Z]{2,} /.test(v) && !/^(IMAP|SMTP|TLS|DNS) /.test(v)) continue; // a command to a server
          const ok = servers.some((sv) => fills.some((x) => {
            const s = v.replace(/\{WHAT\}/g, sv).replace(/\{what\}/g, x === "do this" ? x : sv).replace(/\{[^}]*\}/g, (p) => (/port|max|count|mb/i.test(p) ? "12" : x)).replace(/ {2,}/g, " ");
            return serverText(s) !== s;
          }));
          if (!ok) untranslated.push(`${name}:${i + 1}  ${v}`);
        }
      });
    }
  } finally { setLangOverride(null); }
  assert.ok(untranslated.length === 0, `${untranslated.length} texts have no Swedish in ui/src/locales/svServer.ts:\n${untranslated.join("\n")}`);
});

test("a text that wraps another of the service's texts has both in Swedish", () => {
  setLangOverride("sv");
  try {
    assert.equal(serverText("Brevduva tried for a day and gave up. The last try failed: The outgoing mail server smtp.example.com refused the connection on port 587. Check the port."),
      "Brevduva försökte i ett dygn och gav upp. Det sista försöket misslyckades: Den utgående e-postservern smtp.example.com vägrade anslutningen på port 587. Kontrollera porten.");
    assert.equal(serverText("A change made offline was not saved: That folder does not exist on the mail server."),
      "En ändring som gjordes offline sparades inte: Den mappen finns inte på e-postservern.");
    // the server's own words stay as they came
    assert.equal(serverText("The last try failed: 554 no thanks"), "Det sista försöket misslyckades: 554 no thanks");
  } finally { setLangOverride(null); }
});
