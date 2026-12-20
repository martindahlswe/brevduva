import { useCallback, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, useDialog, useToast } from "./ui.tsx";
import { useLoad, useRun } from "./settingsKit.tsx";
import { fmtMediumDate } from "./format.ts";
import { EncryptionSetup, saveKeyBackup } from "./EncryptionSetup.tsx";
import { serverText, t, tNode, tn } from "./i18n.ts";

interface KeyView {
  id: string; kind: "pgp" | "smime"; hasPrivate: boolean; name: string; emails: string[]; fingerprint: string;
  notBefore: string | null; notAfter: string | null; canSign: boolean; canEncrypt: boolean; status: "valid" | "expired" | "not-yet-valid" | "revoked"; info: any;
  /** made in Brevduva: a passphrase-locked backup can be saved */
  hasBackup?: boolean;
}
interface KeyList { identities: { identityId: string; name: string; email: string; keys: KeyView[] }[]; contacts: KeyView[]; hidden: number }

const ACCEPT = ".asc,.gpg,.pgp,.key,.pub,.crt,.cer,.pem,.der,.p12,.pfx,.p7b,.p7c";
const fp = (s: string) => (s.length > 24 ? s.slice(-16) : s).replace(/(.{4})/g, "$1 ").trim();
const day = (d: string | null) => (d ? fmtMediumDate(new Date(d)) : t("never"));
const toB64 = (f: File) => new Promise<string>((res, rej) => { const r = new FileReader(); r.onload = () => res(String(r.result).split(",")[1] ?? ""); r.onerror = () => rej(r.error); r.readAsDataURL(f); });

function KeyRow({ k, busy, onDelete }: { k: KeyView; busy: boolean; onDelete: () => void }) {
  const limits: string[] = k.info?.limitations ?? [];
  return (
    <div className="list-row">
      <div className="list-row-title">
        <Icon name={k.hasPrivate ? "key" : "shield"} size={16} />
        <b>{k.kind === "pgp" ? t("PGP key") : t("S/MIME certificate")}</b>
        <span className={`chip ${k.status === "valid" ? "ok" : "bad"}`}>{k.status === "valid" ? t("Valid") : k.status === "expired" ? t("Expired") : k.status === "revoked" ? t("Revoked") : t("Not valid yet")}</span>
        {k.hasPrivate && k.canSign && <span className="chip on">{t("Signs")}</span>}
        {k.canEncrypt && <span className="chip on">{k.hasPrivate ? t("Decrypts") : t("Encrypts")}</span>}
        {k.info?.origin === "wkd" && <span className="chip" title={t("Found in their mail provider's key directory")}>{t("From their provider")}</span>}
        {k.info?.origin === "autocrypt" && <span className="chip" title={t("Came with their mail (Autocrypt)")}>{t("From their mail")}</span>}
        {k.info?.origin === "autocrypt" && <span className="chip warn" title={t("Nobody has confirmed this key is theirs, so encrypting to them is never suggested. Import their key to verify it.")}>{t("Unverified")}</span>}
      </div>
      <div className="hint">
        {k.name && <>{k.name} · </>}{k.emails.join(", ")}
        <br />{t("Valid {from} to {until}", { from: day(k.notBefore), until: day(k.notAfter) })}{k.info?.issuer ? <> · {t("issued by {issuer}", { issuer: String(k.info.issuer) })}</> : null}{k.info?.algorithm ? <> · {String(k.info.algorithm)}</> : null}
        <br /><span title={k.fingerprint}>{t("Fingerprint …{fingerprint}", { fingerprint: fp(k.fingerprint) })}</span>
      </div>
      {limits.map((l) => <div key={l} className="note warning">{serverText(l)}</div>)}
      <div className="row list-row-actions">
        {k.hasBackup && <button className="btn sm" onClick={() => saveKeyBackup(k.id)}><Icon name="download" size={14} /> {t("Save backup file…")}</button>}
        <button className="btn sm ghost danger" disabled={busy} aria-label={t("Remove {name}…", { name: k.name || k.emails.join(", ") || k.fingerprint })} onClick={onDelete}><Icon name="trash" size={14} /> {t("Remove…")}</button>
      </div>
    </div>
  );
}

export function SecuritySettings({ account }: { account: AccountSummary }) {
  const toast = useToast();
  const dialog = useDialog();
  const keys = useRun();
  const [list, setList] = useState<KeyList | null>(null);
  const [files, setFiles] = useState<File[]>([]);
  const [password, setPassword] = useState("");
  const [needsPassword, setNeedsPassword] = useState(false);
  const [busy, setBusy] = useState(false);
  const [problems, setProblems] = useState<string[]>([]);
  const [over, setOver] = useState(false);
  const input = useRef<HTMLInputElement>(null);

  const { setErr } = keys;
  const reload = useCallback(() => api<KeyList>(`/accounts/${account.id}/keys`).then(setList).catch((e) => setErr(e.message)), [account.id, setErr]);
  const loaded = useLoad(() => api<KeyList>(`/accounts/${account.id}/keys`).then(setList), [account.id]);

  const run = async (fs: File[], pw?: string) => {
    if (!fs.length) return;
    setBusy(true); setProblems([]);
    try {
      const r = await api<{ imported: { emails: string[]; kind: string; hasPrivate: boolean }[]; errors: string[]; needsPassword: boolean }>(`/accounts/${account.id}/keys/import`, {
        method: "POST", body: JSON.stringify({ files: await Promise.all(fs.map(async (f) => ({ name: f.name, contentBase64: await toB64(f) }))), password: pw || undefined }),
      });
      setProblems(r.errors.map(serverText)); setNeedsPassword(r.needsPassword);
      if (r.imported.length) {
        toast({ kind: "success", message: tn("Added {count} key: {addresses}", "Added {count} keys: {addresses}", r.imported.length, { addresses: r.imported.map((i) => i.emails[0]).join(", ") }) });
        if (!r.needsPassword) { setFiles([]); setPassword(""); }
        reload();
      }
      if (!r.needsPassword && !r.errors.length) { setFiles([]); setPassword(""); }
      if (r.needsPassword) setFiles(fs);
      else if (r.errors.length && !r.imported.length) setFiles(fs);
    } catch (e: any) { setProblems([e.message]); }
    setBusy(false);
  };
  const pick = (fl: FileList | File[] | null) => { const fs = Array.from(fl ?? []); if (fs.length) { setFiles(fs); setPassword(""); setNeedsPassword(false); run(fs); } };
  const remove = async (k: KeyView) => {
    const pgp = k.kind === "pgp", who = k.emails[0] ?? k.name;
    const ok = await dialog.confirm(k.hasPrivate
      ? { title: pgp ? t("Delete your PGP key for {who}?", { who }) : t("Delete your S/MIME certificate for {who}?", { who }), message: t("Its private part is deleted from this app and cannot be brought back here. Mail encrypted to it can no longer be read here, unless you add the key again from a copy."), confirmLabel: t("Delete forever"), danger: true }
      : { title: pgp ? t("Remove the PGP key of {who}?", { who }) : t("Remove the S/MIME certificate of {who}?", { who }), message: t("You can no longer encrypt mail to them or check their signatures, until you add it again."), confirmLabel: t("Remove"), danger: true });
    if (ok) await keys.run(async () => { await api(`/keys/${k.id}`, { method: "DELETE" }); await reload(); }, pgp ? t("Removed the PGP key") : t("Removed the S/MIME certificate"));
  };

  return (
    <div className="stack">
      {list && <EncryptionSetup account={account} addresses={list.identities.map((i) => i.email)} onChanged={reload} />}
      <section className="card">
        <h3>{t("Your keys and certificates")}</h3>
        <p className="hint">
          {t("Used to sign your mail (so people know it is from you) and to read mail encrypted for you. Each sender address lists only the keys and certificates that were issued for exactly that address.")}
        </p>
        {!list ? loaded.view(t("Loading keys and certificates…")) : list.identities.map((i) => (
          <div className="subcard" key={i.identityId}>
            <b>{i.name} <span className="hint">&lt;{i.email}&gt;</span></b>
            {i.keys.length === 0
              ? <EmptyState small icon="key" title={t("No key or certificate yet")} text={t("Add one below to sign and decrypt mail for this address.")} />
              : <div className="list">{i.keys.map((k) => <KeyRow key={k.id} k={k} busy={keys.busy} onDelete={() => remove(k)} />)}</div>}
          </div>
        ))}
        {keys.note}
        {list && list.hidden > 0 && <div className="note">{tn("{count} key is hidden because its address is no longer one of your sender addresses.", "{count} keys are hidden because their addresses are no longer one of your sender addresses.", list.hidden)}</div>}
      </section>

      <section className="card">
        <h3>{t("Add a key or certificate")}</h3>
        <label className={`dropzone${over ? " over" : ""}`}
          onDragOver={(e) => { e.preventDefault(); setOver(true); }} onDragLeave={() => setOver(false)}
          onDrop={(e) => { e.preventDefault(); setOver(false); pick(e.dataTransfer.files); }}>
          <Icon name="upload" size={22} />
          <b>{busy ? t("Reading…") : t("Choose files, or drop them here")}</b>
          <span className="hint">PGP: .asc .gpg .pgp .key .pub &nbsp;·&nbsp; S/MIME: .p12 .pfx .pem .crt .cer .der .p7b</span>
          <input ref={input} type="file" multiple accept={ACCEPT} hidden onChange={(e) => { pick(e.target.files); e.target.value = ""; }} />
        </label>
        {files.length > 0 && <div className="chips">{files.map((f, i) => <span key={i} className="chip"><Icon name="file" size={12} />{f.name}</span>)}</div>}
        {needsPassword && (
          <form className="row" onSubmit={(e) => { e.preventDefault(); run(files, password); }}>
            <input className="grow" type="password" aria-label={t("Password or passphrase")} placeholder={t("Password or passphrase of the file")} value={password} autoFocus onChange={(e) => setPassword(e.target.value)} />
            <button className="btn primary" disabled={busy || !password}>{t("Unlock and add")}</button>
          </form>
        )}
        {problems.map((p, i) => <div key={i} className="note error">{p}</div>)}
        <details className="manual">
          <summary><Icon name="chevronRight" size={14} />{t("Which files can I use, and what happens to them?")}</summary>
          <ul className="hint bullets">
            <li><b>S/MIME:</b> {t("a PKCS#12 file (.p12 or .pfx) holds the certificate and its private key in one file. You can also select a certificate (.crt .cer .pem .der) together with its separate private key (.key .pem); they are matched up for you. Certificate bundles (.p7b .p7c) add other people's certificates.")}</li>
            <li><b>PGP:</b> {t("ASCII-armored (.asc) or binary (.gpg .pgp) key files, for a single key or a whole keyring. A passphrase-protected key asks for its passphrase once and is stored without it.")}</li>
            <li>{tNode("A key with a {private} must belong to one of this account's sender addresses. Keys without a private part (other people's public keys and certificates) can be added for any address, and are used to encrypt mail to them and to check their signatures.", { private: <b>{t("private part")}</b> })}</li>
            <li>{t("Private keys are stored encrypted on this computer, like your mail passwords, with a key your system's keychain keeps. S/MIME encryption needs RSA certificates; ECDSA certificates can sign and check signatures.")}</li>
          </ul>
        </details>
      </section>

      <section className="card">
        <h3>{t("Other people's keys")}</h3>
        <p className="hint">{t("Public keys and certificates of the people you write to. They let you encrypt to them and check their signatures. A certificate in a signed message can be kept with one click when you open that message. OpenPGP keys that come with people's mail are kept (unverified), and keys are looked up at their mail providers when “Look up keys at mail providers” is on.")}</p>
        {list && list.contacts.length === 0 && <EmptyState small icon="shield" title={t("No keys of other people yet")} text={t("Add a public key or certificate above, or keep one from a signed message.")} />}
        {list && list.contacts.length > 0 && <div className="list">{list.contacts.map((k) => <KeyRow key={k.id} k={k} busy={keys.busy} onDelete={() => remove(k)} />)}</div>}
      </section>
    </div>
  );
}
