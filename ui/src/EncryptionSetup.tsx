import { useCallback, useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useRun } from "./settingsKit.tsx";
import { t } from "./i18n.ts";
import "./encryption.css";

interface EncryptionSettings { lookUpKeys: boolean; keepAutocryptKeys: boolean; sendAutocrypt: boolean; autoEncrypt: boolean }
interface EncryptionState { settings: EncryptionSettings; hasPgpKey: boolean }
interface Publishable { email: string; keyId: string; fingerprint: string; submissionAddress: string; state: "sent" | "confirmed" | null }

/** Saves the backup file of a key made here, with the app's Save dialog. */
export const saveKeyBackup = (keyId: string) => { window.location.href = `/api/keys/${keyId}/backup`; };

/**
 * Settings > (account) > Encryption, the easy part: make a key with one button, let people's keys be found by themselves,
 * send yours along, encrypt by itself, and publish your key where your provider offers that.
 */
export function EncryptionSetup({ account, addresses, onChanged }: { account: AccountSummary; addresses: string[]; onChanged: () => void }) {
  const save = useRun();
  const [state, setState] = useState<EncryptionState | null>(null);
  const [making, setMaking] = useState(false);
  const [pass, setPass] = useState("");
  const [again, setAgain] = useState("");
  const [made, setMade] = useState<{ id: string; emails: string[] } | null>(null);
  const [publish, setPublish] = useState<Publishable[]>([]);

  const { setErr } = save;
  const load = useCallback(() => api<EncryptionState>(`/accounts/${account.id}/encryption`).then(setState).catch((e) => setErr(e.message)), [account.id, setErr]);
  // asks the provider, so it comes after the rest; nothing is shown when it offers no publishing
  const loadPublish = useCallback(() => api<{ addresses: Publishable[] }>(`/accounts/${account.id}/encryption/publish`).then((r) => setPublish(r.addresses)).catch(() => setPublish([])), [account.id]);
  useEffect(() => { load(); }, [load]);
  useEffect(() => { if (state?.hasPgpKey) loadPublish(); else setPublish([]); }, [state?.hasPgpKey, loadPublish]);

  const set = (patch: Partial<EncryptionSettings>) => save.run(async () => setState(await api<EncryptionState>(`/accounts/${account.id}/encryption`, { method: "PATCH", body: JSON.stringify(patch) })), t("Saved"));
  const tooShort = pass.length > 0 && pass.length < 8;
  const differs = again.length > 0 && again !== pass;
  const create = () => save.run(async () => {
    const r = await api<{ id: string; emails: string[] }>(`/accounts/${account.id}/keys/create`, { method: "POST", body: JSON.stringify({ passphrase: pass }) });
    setMade(r); setMaking(false); setPass(""); setAgain("");
    await load(); onChanged();
  }, t("Your key is ready"));
  const send = (p: Publishable) => save.run(async () => {
    await api(`/accounts/${account.id}/encryption/publish`, { method: "POST", body: JSON.stringify({ email: p.email }) });
    await loadPublish();
  }, t("Sent your key to {address}", { address: p.submissionAddress }));

  if (!state) return save.note;
  const s = state.settings;
  return (
    <>
      {made && (
        <section className="card key-setup">
          <h3><Icon name="key" size={16} /> {t("Your key is ready")}</h3>
          <p className="hint">
            {t("Mail to {addresses} can now be encrypted, and your messages can be signed. Save a backup of your key somewhere safe, such as a password manager or a USB stick: you need it, and your passphrase, to read your encrypted mail on another computer or after a reinstall.", { addresses: made.emails.join(", ") })}
          </p>
          <div className="row">
            <button className="btn primary" onClick={() => saveKeyBackup(made.id)}><Icon name="download" size={14} /> {t("Save backup file…")}</button>
            <button className="btn ghost" onClick={() => setMade(null)}>{t("Done")}</button>
          </div>
        </section>
      )}
      {!state.hasPgpKey && !made && (
        <section className="card key-setup">
          <h3>{t("Encrypt your mail")}</h3>
          <p className="hint">
            {t("Make an OpenPGP key for {addresses} with one click. People you write to receive it with your mail, so they can write back encrypted, and you can encrypt to everyone whose key Brevduva finds.", { addresses: addresses.length ? addresses.join(", ") : t("this account") })}
          </p>
          {!making ? (
            <div className="row"><button className="btn primary" disabled={save.busy || !addresses.length} onClick={() => setMaking(true)}><Icon name="key" size={14} /> {t("Create my key")}</button></div>
          ) : (
            <form onSubmit={(e) => { e.preventDefault(); if (!tooShort && !differs && pass) create(); }}>
              <label className="hint" htmlFor="key-pass">{t("Choose a passphrase. It locks the backup file of your key; without it the backup can't be opened, so keep it safe.")}</label>
              <input id="key-pass" type="password" autoComplete="new-password" placeholder={t("Passphrase (at least 8 characters)")} value={pass} autoFocus onChange={(e) => setPass(e.target.value)} />
              <input type="password" aria-label={t("Passphrase again")} autoComplete="new-password" placeholder={t("The same passphrase again")} value={again} onChange={(e) => setAgain(e.target.value)} />
              {tooShort && <div className="hint">{t("At least 8 characters.")}</div>}
              {differs && <div className="hint">{t("The two passphrases are not the same.")}</div>}
              <div className="row">
                <button className="btn primary" disabled={save.busy || !pass || tooShort || again !== pass}>{save.busy ? t("Making your key…") : t("Create key")}</button>
                <button type="button" className="btn ghost" onClick={() => { setMaking(false); setPass(""); setAgain(""); }}>{t("Cancel")}</button>
              </div>
            </form>
          )}
        </section>
      )}
      <section className="card">
        <h3>{t("Finding and sharing keys")}</h3>
        <label className="check-row">
          <input type="checkbox" checked={s.keepAutocryptKeys} disabled={save.busy} onChange={(e) => set({ keepAutocryptKeys: e.target.checked })} />
          <span><b>{t("Keep keys that come with mail")}</b><br /><span className="hint">{t("Keeps the key that comes with someone's mail (Autocrypt). Nobody has confirmed such a key, so it is marked unverified and encrypting to it is never suggested.")}</span></span>
        </label>
        <label className="check-row">
          <input type="checkbox" checked={s.lookUpKeys} disabled={save.busy} onChange={(e) => set({ lookUpKeys: e.target.checked })} />
          <span><b>{t("Look up keys at mail providers")}</b><br /><span className="hint">{t("Looks up keys at each recipient's mail provider when you write to them, which tells that provider whom you're writing to.")}</span></span>
        </label>
        <label className="check-row">
          <input type="checkbox" checked={s.sendAutocrypt} disabled={save.busy} onChange={(e) => set({ sendAutocrypt: e.target.checked })} />
          <span><b>{t("Send my key with my mail")}</b><br /><span className="hint">{state.hasPgpKey ? t("Your public key goes along in every message (an Autocrypt header), so people can write back encrypted.") : t("Once you have a key, it goes along in every message (an Autocrypt header), so people can write back encrypted.")}</span></span>
        </label>
        <label className="check-row">
          <input type="checkbox" checked={s.autoEncrypt} disabled={save.busy} onChange={(e) => set({ autoEncrypt: e.target.checked })} />
          <span><b>{t("Encrypt automatically")}</b><br /><span className="hint">{t("When everyone you write to can get encrypted mail, encryption is switched on by itself. You can still switch it off for a message.")}</span></span>
        </label>
        {save.note}
      </section>
      {publish.length > 0 && (
        <section className="card">
          <h3>{t("Publish your key")}</h3>
          <p className="hint">{t("Your mail provider keeps a directory of keys. Once yours is in it, anyone can find it and write to you encrypted.")}</p>
          <div className="list">
            {publish.map((p) => (
              <div className="list-row" key={p.email}>
                <div className="list-row-title"><b>{p.email}</b>{p.state === "confirmed" && <span className="chip ok">{t("Published")}</span>}{p.state === "sent" && <span className="chip">{t("Waiting for your provider")}</span>}</div>
                <div className="hint">
                  {p.state === "sent" ? t("Sent to {address}. Your provider writes back to check it is you: open that message and Brevduva confirms by itself.", { address: p.submissionAddress })
                    : p.state === "confirmed" ? t("Confirmed. Your provider adds your key to its directory.")
                    : t("Your provider takes keys at {address}.", { address: p.submissionAddress })}
                </div>
                {p.state !== "confirmed" && (
                  <div className="row list-row-actions">
                    <button className="btn sm" disabled={save.busy} onClick={() => send(p)}><Icon name="upload" size={14} /> {p.state === "sent" ? t("Send again") : t("Publish")}</button>
                  </div>
                )}
              </div>
            ))}
          </div>
        </section>
      )}
    </>
  );
}
