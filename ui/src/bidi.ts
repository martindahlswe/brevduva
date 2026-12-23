/**
 * Names and addresses as they are shown: a character that turns text around ("right-to-left override" and its kin) in a
 * name must not turn the address beside it, and none belongs in an address or a file name at all. Right-to-left names
 * need none of them: their letters have a direction of their own. The marks a name may hold (U+200E, U+200F, U+061C)
 * only settle where a comma or digit goes, and stay.
 *
 * Where a name stands beside other text it is isolated too: `<bdi>`, or `isolated()` in a text without elements.
 */
const TURNS = /[\u202a-\u202e\u2066-\u2069]/g;
const ALL = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;
const ANY = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]|\\u(?:061c|200[ef]|202[a-e]|206[6-9])/i; // written out or as \u202e

/** A person's name without the characters that turn text around. */
export const plainName = (s: string) => s.replace(TURNS, "");
/** An address or a file name without any direction character. */
export const plainAddress = (s: string) => s.replace(ALL, "");

/** A name inside a text without elements (a tooltip, a sentence): its direction stays its own. */
export const isolated = (s: string) => (/^[\x20-\x7e\xa0-\u024f]*$/.test(s) ? s : `\u2068${plainName(s)}\u2069`);
/** "Name <address>" for a tooltip or a sentence. */
export const shownAddr = (a: { name: string; address: string }) => (a.name ? `${isolated(a.name)} <${plainAddress(a.address)}>` : plainAddress(a.address));

/** Fields that hold an address or a file name, and those that hold a name or a sentence with one in. */
const ADDRESSES = new Set(["fromAddr", "address", "email", "filename", "forwardedFrom", "listPost", "receiptTo"]);
const NAMES = new Set(["fromName", "from", "message"]);

/**
 * An answer of the service (JSON), with the names, addresses and file names of people and mail as above: mail stored by
 * an earlier version may still hold such characters. Everything else, the mail's own text first of all, is as it came.
 */
export function parseAnswer(json: string): any {
  if (!ANY.test(json)) return JSON.parse(json);
  return JSON.parse(json, function (this: any, key: string, value: unknown) {
    if (typeof value === "string") {
      if (ADDRESSES.has(key)) return plainAddress(value);
      if (NAMES.has(key) || (key === "name" && ("address" in this || "email" in this))) return plainName(value);
    } else if (key === "names" && Array.isArray(value)) return value.map((v) => (typeof v === "string" ? plainName(v) : v));
    return value;
  });
}
