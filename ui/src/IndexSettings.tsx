import { useCallback, useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { useDialog } from "./ui.tsx";
import { Field, FoldCard, useRun } from "./settingsKit.tsx";
import { N_, fmtNumber, t, tn } from "./i18n.ts";

const WINDOWS: [number | "default", string][] = [["default", N_("Recommended (the last 2 years)")], [6, N_("The last 6 months")], [12, N_("The last year")], [36, N_("The last 3 years")], [0, N_("Everything")]];

/** A card's settings didn't load: said once for the page (IndexSettings), and the card shows no made-up values. */
type OnLoadFail = (message: string) => void;
const NotLoaded = ({ title }: { title: string }) => (
  <section className="card"><h3>{title}</h3><p className="hint">{t("Not loaded.")}</p></section>
);

/** How much mail the first sync brings in. Older mail stays on the server: it is searched there, and can be loaded any time. */
function SyncWindow({ account, onLoadFail }: { account: AccountSummary; onLoadFail: OnLoadFail }) {
  const [st, setSt] = useState<{ months: number | null; default: number; olderOnServer: number } | null>(null);
  const [failed, setFailed] = useState(false);
  const { run, busy, note } = useRun();
  const load = () => api<NonNullable<typeof st>>(`/accounts/${account.id}/sync-window`).then(setSt);
  useEffect(() => { load().catch((e) => { setFailed(true); onLoadFail(e?.message || String(e)); }); }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const value = st?.months == null ? "default" : String(st.months);
  const save = (v: string, loadNow = false) => run(async () => {
    await api(`/accounts/${account.id}/sync-window`, { method: "PUT", body: JSON.stringify({ months: v === "default" ? null : Number(v), loadNow }) });
    await load();
  }, loadNow ? t("Loading older mail in the background") : t("Saved"));
  if (failed) return <NotLoaded title={t("How much mail to keep in sync")} />;
  return (
    <section className="card">
      <h3>{t("How much mail to keep in sync")}</h3>
      <p className="hint">
        {t("The first time a folder is opened, only recent mail is copied into this app, so a huge mailbox is ready in moments and does not slow the mail server. Older mail stays on the server: searching still finds it (the newest matches are added as you search), and you can load it at any time.")}
      </p>
      <Field label={t("When a folder is first synced, bring in")} hint={t("Applies to folders that have not been synced yet. Folders that are already synced keep what they have.")}>
        <select className="w-medium" value={value} disabled={busy || !st} onChange={(e) => save(e.target.value)}>
          {WINDOWS.map(([v, l]) => <option key={v} value={v}>{t(l)}</option>)}
        </select>
      </Field>
      {st && st.olderOnServer > 0 && (
        <div className="row">
          <span className="hint">{tn("{count} older message is still only on the server.", "{count} older messages are still only on the server.", st.olderOnServer, { count: fmtNumber(st.olderOnServer) })}</span>
          <button className="btn" disabled={busy} onClick={() => save(value, true)}>{t("Load them all now")}</button>
        </div>
      )}
      {note}
    </section>
  );
}

const OFFLINE: [string, string][] = [["30", N_("The last 30 days")], ["90", N_("The last 3 months")], ["365", N_("The last year")], ["all", N_("All mail synced to this app")]];

/** What is kept on this computer to read without a connection: how many days of mail, and messages with large attachments. */
function OfflineWindow({ account, onLoadFail }: { account: AccountSummary; onLoadFail: OnLoadFail }) {
  const [st, setSt] = useState<{ days: number | null; attachments: boolean; defaultDays: number } | null>(null);
  const [failed, setFailed] = useState(false);
  const { run, busy, note } = useRun();
  useEffect(() => { api<NonNullable<typeof st>>(`/accounts/${account.id}/offline`).then(setSt).catch((e) => { setFailed(true); onLoadFail(e?.message || String(e)); }); }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const value = st?.days == null ? "all" : String(st.days);
  const choices = st && st.days != null && !OFFLINE.some(([v]) => v === value) ? [...OFFLINE, [value, ""] as [string, string]] : OFFLINE;
  const save = (days: string, attachments: boolean) => run(async () => {
    setSt(await api(`/accounts/${account.id}/offline`, { method: "PUT", body: JSON.stringify({ days: days === "all" ? null : Number(days), attachments }) }));
  }, t("Saved. Mail is downloaded in the background"));
  if (failed) return <NotLoaded title={t("Reading offline")} />;
  return (
    <section className="card">
      <h3>{t("Reading offline")}</h3>
      <p className="hint">
        {t("Recent mail is kept on this computer so you can read it without a connection. Keeping more takes more disk space and a while to download the first time; it is read-only and marks nothing as read.")}
      </p>
      <Field label={t("Keep for reading offline")} hint={t("Mail older than the sync setting above is not in this app at all, so it can't be kept offline either.")}>
        <select className="w-medium" value={value} disabled={busy || !st} onChange={(e) => save(e.target.value, st?.attachments ?? false)}>
          {choices.map(([v, l]) => <option key={v} value={v}>{l ? t(l) : tn("The last {count} day", "The last {count} days", Number(v))}</option>)}
        </select>
      </Field>
      <label className="check-row">
        <input type="checkbox" checked={st?.attachments ?? false} disabled={busy || !st} onChange={(e) => save(value, e.target.checked)} />
        <span><b>{t("Also keep messages with large attachments")}</b>
          <span className="field-hint">{t("When this is off, messages over 512 KB are downloaded when you open them.")}</span></span>
      </label>
      {note}
    </section>
  );
}

/** How new mail in folders other than the Inbox is heard of: NOTIFY where the server has it, else extra connections. */
function OtherFolders({ account, onLoadFail }: { account: AccountSummary; onLoadFail: OnLoadFail }) {
  const [st, setSt] = useState<{ extra: number; max: number; mode: string; folders: string[] } | null>(null);
  const [failed, setFailed] = useState(false);
  const { run, busy, note } = useRun();
  const load = () => api<NonNullable<typeof st>>(`/accounts/${account.id}/watch`).then(setSt);
  useEffect(() => { load().catch((e) => { setFailed(true); onLoadFail(e?.message || String(e)); }); }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const save = (extra: number) => run(async () => {
    setSt(await api(`/accounts/${account.id}/watch`, { method: "PUT", body: JSON.stringify({ extra }) }));
  }, t("Saved"));
  const now = !st ? "" : st.mode === "notify"
    ? t("This mail server announces new mail in every folder over one connection, so no extra connections are needed.")
    : st.mode === "poll" ? t("This mail server cannot announce new mail; all folders are checked every minute.")
    : st.folders.length ? t("Watched now: {folders}.", { folders: st.folders.join(", ") }) : "";
  if (failed) return <NotLoaded title={t("New mail in other folders")} />;
  // a server that announces every folder needs no extra connections: the choice would change nothing, so it isn't offered
  if (st?.mode === "notify") return (
    <section className="card">
      <h3>{t("New mail in other folders")}</h3>
      <p className="hint">{now}</p>
    </section>
  );
  // otherwise a choice few need: folded away, unless it was changed from the recommended one
  return (
    <FoldCard title={t("New mail in other folders")} about={t("Extra connections for folders the mail server can't watch.")} open={!!st && st.extra !== 2}>
      <p className="hint">
        {t("New mail in the Inbox shows up at once. Where the mail server can say when other folders change, they show new mail at once too. Where it cannot, the app can keep extra connections open to the folders that got the most mail lately; the rest are checked every few minutes.")}
      </p>
      <Field label={t("Extra connections when needed")} hint={now || undefined}>
        <select className="w-medium" aria-label={t("Extra connections")} value={st?.extra ?? ""} disabled={busy || !st} onChange={(e) => save(Number(e.target.value))}>
          <option value={2}>{t("Up to 2 (recommended)")}</option>
          <option value={1}>1</option>
          <option value={0}>{t("None (check other folders every few minutes)")}</option>
        </select>
      </Field>
      {note}
    </FoldCard>
  );
}

/** Opt-in local index of message text: toggle, progress, and what it does. */
export function IndexSettings({ account, onChanged }: { account: AccountSummary; onChanged: () => void }) {
  const dialog = useDialog();
  const [st, setSt] = useState<{ enabled: boolean; total: number; indexed: number; running: boolean } | null>(null);
  const [loadErr, setLoadErr] = useState("");
  const { run, busy, note } = useRun();
  const load = () => api<NonNullable<typeof st>>(`/accounts/${account.id}/index`).then((x) => { setSt(x); setLoadErr(""); }).catch((e) => setLoadErr(e.message));
  useEffect(() => { load(); const timer = setInterval(load, 3000); return () => clearInterval(timer); }, [account.id]); // eslint-disable-line react-hooks/exhaustive-deps

  const set = (enabled: boolean) => run(async () => { setSt(await api(`/accounts/${account.id}/index`, { method: "PATCH", body: JSON.stringify({ enabled }) })); onChanged(); },
    enabled ? t("Indexing message text in the background") : t("The text index is turned off and deleted"));
  const turnOff = async () => {
    if (await dialog.confirm({ title: t("Turn off and delete this account's text index?"), message: t("Searching message text will need the mail server again until you turn it back on."), confirmLabel: t("Turn off and delete"), danger: true }))
      await set(false);
  };
  const pct = st && st.total ? Math.floor((st.indexed / st.total) * 100) : 0;
  // the cards' settings that didn't load: one message for the page, and one Try again that loads them all again
  const [cardErr, setCardErr] = useState("");
  const [attempt, setAttempt] = useState(0);
  const onLoadFail = useCallback((m: string) => setCardErr((e) => e || m), []);
  const pageErr = cardErr || (!st ? loadErr : "");
  const retry = () => { setCardErr(""); setLoadErr(""); setAttempt((n) => n + 1); load(); };

  return (
    <div className="stack">
      {pageErr && (
        <div className="note error" role="alert">
          {t("Some of these settings couldn't be loaded: {error}", { error: pageErr })}{" "}
          <button type="button" className="btn sm" onClick={retry}>{t("Try again")}</button>
        </div>
      )}
      <SyncWindow key={`w${attempt}`} account={account} onLoadFail={onLoadFail} />
      <OfflineWindow key={`o${attempt}`} account={account} onLoadFail={onLoadFail} />
      <OtherFolders key={`f${attempt}`} account={account} onLoadFail={onLoadFail} />
      {!st && loadErr ? <NotLoaded title={t("Search inside message text")} /> : <section className="card">
        <h3>{t("Search inside message text")}</h3>
        <p className="hint">
          {t("Search always covers sender, recipients and subject. Turn this on to also search inside message text, instantly. Each message is downloaded once (read-only, nothing is marked as read) and a word index is stored in this app's database. Junk and Trash are skipped.")}
        </p>
        {st?.enabled ? (
          <>
            <div className="progress" role="progressbar" aria-label={t("Messages indexed")} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${pct}%` }} /></div>
            <div className="hint">
              {tn("{indexed} of {count} message indexed ({pct}%)", "{indexed} of {count} messages indexed ({pct}%)", st.total, { indexed: fmtNumber(st.indexed), count: fmtNumber(st.total), pct })}
              {" · "}{st.indexed < st.total ? (st.running ? t("working…") : t("waiting for the next run")) : t("up to date")}
            </div>
            <div><button className="btn" disabled={busy} onClick={turnOff}>{t("Turn off…")}</button></div>
          </>
        ) : (
          <div><button className="btn primary" disabled={busy || !st} onClick={() => set(true)}>{busy ? t("Starting…") : t("Turn on message text index")}</button></div>
        )}
        {note}
      </section>}
    </div>
  );
}
