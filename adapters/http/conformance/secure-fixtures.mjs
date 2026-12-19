// Step 10 fixtures for compare.mjs: throwaway PGP keys (openpgp.js) and S/MIME certificates (node-forge), and signed or
// encrypted messages built with the judge's code (judge/). Made once and kept in recorded/test-only-keys-and-mail.json,
// so every run gives the service the same keys and mail as the reference answers were recorded with; the certificates
// are valid for a hundred years. Test keys only: nothing in them belongs to anyone.
import { createRequire } from "node:module";
import { generateKeyPairSync } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const here = import.meta.dirname;
const FILE = join(here, "recorded", "test-only-keys-and-mail.json");
const need = createRequire(join(here, "judge", "mime.ts"));
const openpgp = need("openpgp");
const forge = need("node-forge");
const { parsePgp, pgpDecrypt, pgpVerify } = await import("./judge/pgp.ts");
const { parseSmime, smimeSign, smimeEncrypt, smimeDecrypt, readSigned } = await import("./judge/smime.ts");
const mime = await import("./judge/mime.ts");
const b64 = (s) => Buffer.from(s).toString("base64");
const stored = (pem, privPem) => ({ ...parseSmime([{ name: "x", data: Buffer.from(pem + (privPem ?? "")) }]).keys[0], id: "x" });

/** The fixtures: made fresh with `make`, else those kept in recorded/test-only-keys-and-mail.json. */
export async function secureFixtures({ make = false } = {}) {
  if (!make && !existsSync(FILE)) throw new Error(`${FILE} is missing: restore it from git (new keys would no longer match the reference answers)`);
  const kept = make ? await made() : JSON.parse(readFileSync(FILE, "utf8"));
  if (make) writeFileSync(FILE, `${JSON.stringify(kept, null, 1)}\n`);
  return { messages: kept.messages.map((m) => Buffer.from(m, "base64")), vars: kept.vars, judge: await judgeWith(kept.parties) };
}

async function made() {
  // ---- PGP: your own key (protected by a passphrase), Bo's, and Carol's (never imported)
  const gen = (name, email, passphrase) => openpgp.generateKey({ type: "ecc", userIDs: [{ name, email }], format: "armored", ...(passphrase ? { passphrase } : {}) });
  const own = await gen("Uno Uno", "uno@example.test", "pw");
  const bo = await gen("Bo", "bo@example.test");
  const carol = await gen("Carol", "carol@example.test");
  const readPriv = async (k, passphrase) => {
    const key = await openpgp.readPrivateKey({ armoredKey: k });
    return passphrase ? openpgp.decryptKey({ privateKey: key, passphrase }) : key;
  };
  const boPriv = await readPriv(bo.privateKey);

  // ---- S/MIME: a CA, your own certificate (PKCS#12), Dave's (kept as a contact), Erin's (not), and a web server's
  const keyPair = () => {
    const { privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
    const priv = forge.pki.privateKeyFromPem(privateKey.export({ type: "pkcs1", format: "pem" }));
    return { privateKey: priv, publicKey: forge.pki.setRsaPublicKey(priv.n, priv.e) };
  };
  const day = 86_400_000;
  let serial = 1;
  const cert = (subject, keys, issuer, ext) => {
    const c = forge.pki.createCertificate();
    c.publicKey = keys.publicKey;
    c.serialNumber = `0${serial++}`;
    c.validity.notBefore = new Date(Date.now() - day);
    c.validity.notAfter = new Date(Date.now() + 36500 * day);
    c.setSubject(subject);
    c.setIssuer(issuer ? issuer.cert.subject.attributes : subject);
    c.setExtensions(ext);
    c.sign(issuer ? issuer.keys.privateKey : keys.privateKey, forge.md.sha256.create());
    return c;
  };
  const caKeys = keyPair();
  const ca = { keys: caKeys, cert: cert([{ name: "commonName", value: "Test Mail CA" }, { name: "organizationName", value: "Test, Inc." }], caKeys, null,
    [{ name: "basicConstraints", cA: true, critical: true }, { name: "keyUsage", keyCertSign: true, cRLSign: true, critical: true }]) };
  const person = (cn, email, eku = { name: "extKeyUsage", emailProtection: true }) => {
    const keys = keyPair();
    const c = cert([{ name: "commonName", value: cn }], keys, ca, [
      { name: "basicConstraints", cA: false }, { name: "keyUsage", digitalSignature: true, keyEncipherment: true, critical: true }, eku,
      { name: "subjectAltName", altNames: [{ type: 1, value: email }] },
    ]);
    return { keys, cert: c, pem: forge.pki.certificateToPem(c) };
  };
  const me = person("Uno Uno", "uno@example.test");
  const dave = person("Dave", "dave@example.test");
  const erin = person("Erin", "erin@example.test");
  const web = person("web.example.test", "web@example.test", { name: "extKeyUsage", serverAuth: true });
  const p12 = forge.asn1.toDer(forge.pkcs12.toPkcs12Asn1(me.keys.privateKey, [me.cert, ca.cert], "pw", { algorithm: "3des" })).getBytes();
  const caPem = forge.pki.certificateToPem(ca.cert);
  const priv = (who) => forge.pki.privateKeyToPem(who.keys.privateKey);
  const meStored = stored(me.pem + caPem), daveStored = stored(dave.pem + caPem, priv(dave)), erinStored = stored(erin.pem + caPem, priv(erin));

  // ---- messages, as they would arrive
  const crlf = (l) => l.join("\r\n");
  const head = (from, subject, id, type = "text/html; charset=utf-8") => [
    "Date: Wed, 09 Dec 2026 10:00:00 +0000", `From: ${from}`, "To: Uno Uno <uno@example.test>", `Subject: ${subject}`, `Message-ID: <${id}@example.test>`,
    "MIME-Version: 1.0", `Content-Type: ${type}`,
  ];
  const html = (from, subject, id, words) => Buffer.from(crlf([...head(from, subject, id), "", `<p>${words}</p><p><img src="https://tracker.example.test/p.png" alt="x"></p>`, ""]));
  const withFile = (from, subject, id, words) => Buffer.from(crlf([...head(from, subject, id, 'multipart/mixed; boundary="f"'), "",
    "--f", "Content-Type: text/html; charset=utf-8", "", `<p>${words}</p><p><img src="https://tracker.example.test/p.png" alt="x"></p>`,
    "--f", 'Content-Type: text/plain; name="hemligt.txt"', 'Content-Disposition: attachment; filename="hemligt.txt"', "", "Bara för dig.", "--f--", ""]));
  const pgpSigned = async (raw, key) => {
    const { outer, entity } = mime.entityOf(raw);
    const sig = await openpgp.sign({ message: await openpgp.createMessage({ binary: mime.trimTrailingCrlf(entity) }), signingKeys: key, detached: true });
    return mime.assembleSigned(outer, entity, { protocol: "application/pgp-signature", micalg: "pgp-sha256", sigType: "application/pgp-signature", sigName: "signature.asc", signature: Buffer.from(sig), sigEncoding: "7bit" });
  };
  const pgpEncrypted = async (raw, to, signer) => {
    const { outer, entity } = mime.entityOf(raw);
    const armored = await openpgp.encrypt({ message: await openpgp.createMessage({ binary: entity }), encryptionKeys: await openpgp.readKey({ armoredKey: to }), ...(signer ? { signingKeys: signer } : {}) });
    return mime.assemblePgpEncrypted(outer, armored);
  };
  const smimeSigned = (raw, k) => {
    const { outer, entity } = mime.entityOf(raw);
    return mime.assembleSigned(outer, entity, { protocol: "application/pkcs7-signature", micalg: "sha-256", sigType: "application/pkcs7-signature", sigName: "smime.p7s", signature: smimeSign(mime.trimTrailingCrlf(entity), k), sigEncoding: "base64" });
  };
  const smimeOpaque = (raw, who) => {
    const { outer, entity } = mime.entityOf(raw);
    const p7 = forge.pkcs7.createSignedData();
    p7.content = forge.util.createBuffer(entity.toString("latin1"));
    p7.addCertificate(who.cert);
    p7.addSigner({ key: who.keys.privateKey, certificate: who.cert, digestAlgorithm: forge.pki.oids.sha256,
      authenticatedAttributes: [{ type: forge.pki.oids.contentType, value: forge.pki.oids.data }, { type: forge.pki.oids.messageDigest }, { type: forge.pki.oids.signingTime, value: new Date() }] });
    p7.sign();
    const der = Buffer.from(forge.asn1.toDer(p7.toAsn1()).getBytes(), "latin1");
    return Buffer.concat([Buffer.from(outer.map((h) => h.raw).join("\r\n") + "\r\n", "latin1"),
      Buffer.from(crlf(['Content-Type: application/pkcs7-mime; smime-type=signed-data; name="smime.p7m"', "Content-Transfer-Encoding: base64", "", ...der.toString("base64").match(/.{1,76}/g), ""]))]);
  };
  const smimeEnveloped = (raw, to) => {
    const { outer, entity } = mime.entityOf(raw);
    return mime.assembleSmimeEnveloped(outer, smimeEncrypt(entity, [to]));
  };
  const BO = "Bo <bo@example.test>", DAVE = "Dave <dave@example.test>", ERIN = "Erin <erin@example.test>";
  const messages = [
    await pgpSigned(html(BO, "S1 PGP signerat", "s1", "Signerat av Bo."), boPriv),
    await pgpEncrypted(withFile(BO, "S2 PGP krypterat", "s2", "Hemligt från Bo."), own.publicKey, boPriv),
    await pgpEncrypted(html(BO, "S3 PGP till Carol", "s3", "Bara Carol."), carol.publicKey),
    smimeSigned(html(DAVE, "S4 SMIME signerat", "s4", "Signerat av Dave."), daveStored),
    smimeSigned(html(ERIN, "S5 SMIME okand", "s5", "Signerat av Erin."), erinStored),
    smimeEnveloped(withFile(DAVE, "S6 SMIME krypterat", "s6", "Krypterat utan signatur."), meStored),
    smimeOpaque(html(ERIN, "S7 SMIME ogenomskinligt", "s7", "Inuti signaturen."), erin),
    await pgpSigned(html("Mallory <mallory@example.test>", "S8 Fel avsandare", "s8", "Bos nyckel, annan avsändare."), boPriv),
    Buffer.from(crlf([...head(BO, "S9 Trasigt", "s9", 'multipart/encrypted; protocol="application/pgp-encrypted"; boundary="e"'), "",
      "--e", "Content-Type: application/pgp-encrypted", "", "Version: 1", "--e", "Content-Type: application/octet-stream", "",
      "-----BEGIN PGP MESSAGE-----", "", "bm90IGEgbWVzc2FnZQ==", "-----END PGP MESSAGE-----", "--e--", ""])),
    smimeSigned(smimeEnveloped(html(DAVE, "S10 SMIME krypterat och signerat", "s10", "Både och."), meStored), daveStored),
  ];

  // ---- what the import checks send (the same for both services)
  const vars = {
    pgpOwn: b64(own.privateKey), pgpBo: b64(bo.publicKey), pgpBoBin: Buffer.from((await openpgp.readKey({ armoredKey: bo.publicKey })).write()).toString("base64"),
    pgpCarolPriv: b64(carol.privateKey), p12: Buffer.from(p12, "latin1").toString("base64"),
    pgpCarol: b64(carol.publicKey), davePem: b64(dave.pem + caPem), webPem: b64(web.pem),
    garbage: b64("not a key at all"),
  };

  // ---- every party's keys, for the judge
  const parties = { pgp: { uno: [own.privateKey, "pw"], bo: [bo.privateKey], carol: [carol.privateKey] },
    smime: { uno: [me.pem + caPem, priv(me)], dave: [dave.pem + caPem, priv(dave)] } };
  return { messages: messages.map((m) => m.toString("base64")), vars, parties };
}

/** The judge of what the service sent: read with judge/ and every party's keys. */
async function judgeWith(parties) {
  const pgpKey = async (armored, pw) => ({ ...(await parsePgp(Buffer.from(armored), pw)).keys[0], id: "x" });
  const pgpParties = {};
  for (const [who, [k, pw]] of Object.entries(parties.pgp)) pgpParties[who] = await pgpKey(k, pw);
  const smimeParties = Object.fromEntries(Object.entries(parties.smime).map(([who, [pem, privPem]]) => [who, stored(pem, privPem)]));
  // the words of a message: each part decoded (boundaries are random, so left out)
  const words = (b) => {
    const { head, body } = mime.splitMessage(b);
    const ct = mime.parseContentType(mime.headerValue(mime.parseHeaders(head), "content-type"));
    if (ct.type.startsWith("multipart/")) return mime.splitMultipart(body, ct.params.boundary).map(words).join(" | ");
    return mime.partBody(b).body.toString("utf8").replace(/<[^>]*>/g, " ").replace(/=\r?\n/g, "").replace(/\s+/g, " ").trim().slice(0, 80);
  };
  async function judge(raw, depth = 0) {
    const { head, body } = mime.splitMessage(raw);
    const hs = mime.parseHeaders(head);
    const ct = mime.parseContentType(mime.headerValue(hs, "content-type"));
    const from = (mime.headerValue(hs, "from") ?? "").match(/[^<\s]+@[^>\s]+/)?.[0] ?? "";
    const kind = mime.secureKindOf(mime.headerValue(hs, "content-type"));
    const out = { kind: kind ?? ct.type, to: mime.headerValue(hs, "to"), cc: mime.headerValue(hs, "cc"), bcc: mime.headerValue(hs, "bcc"), subject: mime.headerValue(hs, "subject") };
    if (depth > 3 || !kind) return { ...out, text: words(raw) };
    if (kind === "pgp-signed" || kind === "smime-signed") {
      const [entity, sig] = mime.splitMultipart(body, ct.params.boundary);
      const sigBody = mime.partBody(sig).body;
      const known = kind === "pgp-signed" ? [pgpParties.uno] : [smimeParties.uno];
      const v = kind === "pgp-signed" ? await pgpVerify(entity, sigBody.toString("latin1"), known, from)
        : readSigned(sigBody).verify(entity, known, from);
      return { ...out, signature: v.status, signer: v.signer?.email, inner: await judge(entity, depth + 1) };
    }
    if (kind === "pgp-encrypted") {
      const armored = mime.partBody(mime.splitMultipart(body, ct.params.boundary)[1]).body.toString("latin1");
      const readers = [], inner = [];
      for (const [who, k] of Object.entries(pgpParties)) {
        const r = await pgpDecrypt(armored, [k], [pgpParties.uno], from).catch(() => null);
        if (r?.data) { readers.push(who); inner.push({ signature: r.signature?.status, ...(await judge(r.data, depth + 1)) }); }
      }
      return { ...out, readers, inner: inner[0] };
    }
    const der = Buffer.from(body.toString("latin1").replace(/\s+/g, ""), "base64");
    if (kind === "smime-opaque-signed") return { ...out, inner: await judge(readSigned(der).content, depth + 1) };
    const readers = [];
    let inner;
    for (const [who, k] of Object.entries(smimeParties)) {
      let r;
      try { r = smimeDecrypt(der, [k]); } catch { r = null; }
      if (Buffer.isBuffer(r)) { readers.push(who); inner = await judge(r, depth + 1); }
    }
    return { ...out, readers, inner };
  }
  return judge;
}
