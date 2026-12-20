import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { useDialog } from "./ui.tsx";
import { Field, useRun } from "./settingsKit.tsx";
import { fmtDateTime } from "./format.ts";
import { serverText, t, tn } from "./i18n.ts";

/** A calendar read from a web address (an .ics or webcal:// feed): read-only, read again every hour. */
export interface Subscription { id: string; name: string; url: string; color: string; enabled: boolean; syncedAt: string | null; error: string | null; events: number }

/** Subscribes to the calendar at `url` (webcal://, https:// or without a scheme); its own name unless `name` is given. */
export const subscribe = (url: string, name?: string) =>
  api<Subscription>("/calendar/subscriptions", { method: "POST", body: JSON.stringify({ url, ...(name?.trim() ? { name: name.trim() } : {}) }) });
export const refreshSubscription = (id: string) => api<Subscription>(`/calendar/subscriptions/${id}/refresh`, { method: "POST" });
export const renameSubscription = (id: string, name: string) => api(`/calendar/subscriptions/${id}`, { method: "PATCH", body: JSON.stringify({ name }) });
export const unsubscribe = (id: string) => api(`/calendar/subscriptions/${id}`, { method: "DELETE" });

/** The question before unsubscribing, the same wherever it's asked. */
export const unsubscribeQuestion = (name: string) => ({
  title: t("Unsubscribe from {name}?", { name }),
  message: t("Its events leave the calendar here. You can subscribe again with the same address."),
  confirmLabel: t("Unsubscribe"),
  danger: true,
});

/**
 * Settings > Calendars and contacts > Subscribed calendars: calendars read from a web address, such as public holidays,
 * a school's terms or a team's fixtures. Read-only; checked for changes every hour.
 */
export function SubscriptionSettings({ onChanged }: { onChanged?: () => void }) {
  const dialog = useDialog();
  const [list, setList] = useState<Subscription[] | null>(null);
  const [url, setUrl] = useState("");
  const [name, setName] = useState("");
  const { run, busy, note, setErr } = useRun();
  const load = () => api<Subscription[]>("/calendar/subscriptions").then(setList);
  useEffect(() => { load().catch((e) => setErr(e.message)); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  const after = async () => { await load(); onChanged?.(); };

  const add = (e: React.FormEvent) => {
    e.preventDefault();
    if (!url.trim()) return;
    void run(async () => { const s = await subscribe(url, name); setUrl(""); setName(""); await after(); return s; }, t("Subscribed. Its events are in the calendar"));
  };
  const rename = async (s: Subscription) => {
    const n = await dialog.prompt({ title: t("Rename subscribed calendar"), label: t("Name"), initial: s.name, confirmLabel: t("Rename") });
    if (n?.trim() && n.trim() !== s.name) void run(async () => { await renameSubscription(s.id, n.trim()); await after(); }, t("Renamed"));
  };
  const remove = async (s: Subscription) => {
    if (await dialog.confirm(unsubscribeQuestion(s.name))) void run(async () => { await unsubscribe(s.id); await after(); }, t("Unsubscribed from {name}", { name: s.name }));
  };
  const color = (s: Subscription, c: string) => run(async () => { await api(`/dav/collections/${s.id}`, { method: "PATCH", body: JSON.stringify({ color: c }) }); await after(); });
  const show = (s: Subscription, on: boolean) => run(async () => { await api(`/dav/collections/${s.id}`, { method: "PATCH", body: JSON.stringify({ enabled: on }) }); await after(); });

  return (
    <section className="card">
      <h3>{t("Subscribed calendars")}</h3>
      <p className="hint">{t("Add a calendar from a web address, such as public holidays, school terms, a team's fixtures or an on-call rota. Subscribed calendars are read-only here and are checked for changes every hour.")}</p>
      {list?.map((s) => (
        <div key={s.id} className="dav-row sub-row">
          <label className="check-row grow">
            <input type="checkbox" checked={s.enabled} disabled={busy} onChange={(e) => show(s, e.target.checked)} />
            <span className="shrink">
              <b>{s.name}</b>
              <span className="field-hint sub-url" title={s.url}>{s.url}</span>
              <span className="field-hint">
                {tn("{count} event", "{count} events", s.events)}
                {s.syncedAt && <> · {t("updated {when}", { when: fmtDateTime(new Date(s.syncedAt)) })}</>}
              </span>
              {s.error && <span className="note error">{t("Could not be read: {error}", { error: serverText(s.error) })}</span>}
            </span>
          </label>
          <input type="color" className="color-input" aria-label={t("Colour of {name}", { name: s.name })} value={s.color || "#1c58d9"} disabled={busy} onChange={(e) => color(s, e.target.value)} />
          <button className="btn sm" disabled={busy} onClick={() => run(async () => { await refreshSubscription(s.id); await after(); }, t("Up to date"))}><Icon name="refresh" size={14} /> {t("Refresh")}</button>
          <button className="btn sm" disabled={busy} aria-label={t("Rename {name}…", { name: s.name })} onClick={() => rename(s)}>{t("Rename…")}</button>
          <button className="btn sm danger" disabled={busy} onClick={() => remove(s)}>{t("Unsubscribe…")}</button>
        </div>
      ))}
      <form className="form-grid g2 sub-add" onSubmit={add}>
        <Field label={t("Calendar address")} hint={t("Starts with https:// or webcal://. Calendars offer it as “Subscribe”, “iCal” or “Share link”.")}>
          <input type="url" inputMode="url" value={url} placeholder="webcal://…" disabled={busy} onChange={(e) => setUrl(e.target.value)} />
        </Field>
        <Field label={t("Name (optional)")} hint={t("Without one, the calendar's own name is used.")}>
          <input value={name} disabled={busy} onChange={(e) => setName(e.target.value)} />
        </Field>
        <div className="row"><button className="btn primary" type="submit" disabled={busy || !url.trim()}><Icon name="plus" size={16} /> {busy ? t("Subscribing…") : t("Subscribe")}</button></div>
      </form>
      {note}
    </section>
  );
}
