// The recipient chips' locks (ui/src/keyTrust.ts): a key that only came with someone's mail (Autocrypt) is shown as
// unverified, never as a verified one; an imported key, one from their provider, or an S/MIME certificate is verified.
import { test } from "node:test";
import assert from "node:assert/strict";
import { lockOf, lockText, unverifiedOf } from "../ui/src/keyTrust.ts";

test("a key from their mail alone is unverified", () => {
  assert.equal(lockOf({ pgp: true, smime: false, pgpUnverified: true }), "unverified");
  assert.equal(lockOf({ pgp: true, smime: false, pgpUnverified: false }), "verified");
  // a certificate for them is enough, whatever their OpenPGP key
  assert.equal(lockOf({ pgp: true, smime: true, pgpUnverified: true }), "verified");
  assert.equal(lockOf({ pgp: false, smime: false, looking: true }), "looking");
  assert.equal(lockOf({ pgp: false, smime: false }), "none");
});

test("the chip says why", () => {
  const ac = { pgp: true, smime: false, pgpFrom: "autocrypt", pgpUnverified: true };
  assert.match(lockText(ac)[0]!, /^Unverified key/);
  assert.equal(lockText({ ...ac, pgpStale: true }).length, 2);
  assert.equal(lockText({ pgp: true, smime: false, pgpFrom: "wkd" })[0], "{address} can get encrypted mail (key found at their mail provider)");
  assert.equal(lockText({ pgp: true, smime: false, pgpFrom: null })[0], "{address} can get encrypted mail");
});

test("the composer names the unverified ones", () => {
  assert.deepEqual(unverifiedOf([
    { email: "a@x.se", pgp: true, smime: false, pgpUnverified: true },
    { email: "b@x.se", pgp: true, smime: false, pgpUnverified: false },
    { email: "c@x.se", pgp: false, smime: false },
  ]), ["a@x.se"]);
});
