// Calendars and contacts on another server (ui/src/davAddress.ts): when the server asked sends calendar and contacts
// requests elsewhere (its DNS records or its /.well-known/ address), the app offers that address and uses it only when
// the user says so.
import { test } from "node:test";
import assert from "node:assert/strict";
import { otherServer } from "../ui/src/davAddress.ts";
import { serverText, setLangOverride } from "../ui/src/i18n.ts";

(globalThis as any).localStorage ??= { getItem: () => null, setItem: () => {}, removeItem: () => {} };

const redirect = "example.com sends calendar and contacts requests to dav.provider.example. To use that server, enter https://dav.provider.example/dav/ as the server address.";
const dns = "The DNS records of example.com send calendar and contacts requests to dav.example.net. To use that server, enter https://dav.example.net/ as the server address.";

test("the address offered is read from the answer, in English and in Swedish", () => {
  assert.equal(otherServer(redirect), "https://dav.provider.example/dav/");
  assert.equal(otherServer(dns), "https://dav.example.net/");
  setLangOverride("sv");
  try {
    const sv = serverText(redirect);
    assert.match(sv, /^example\.com skickar kalender- och kontaktförfrågningar till dav\.provider\.example\. Ange https:\/\/dav\.provider\.example\/dav\/ som serveradress/);
    assert.equal(otherServer(sv), "https://dav.provider.example/dav/");
    assert.equal(otherServer(serverText(dns)), "https://dav.example.net/");
  } finally {
    setLangOverride(null);
  }
});

test("other refusals offer nothing", () => {
  assert.equal(otherServer("The server did not accept the user name and password."), null);
  assert.equal(otherServer("Could not reach dav.example.com."), null);
});
