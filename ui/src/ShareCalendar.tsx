import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { t } from "./i18n.ts";
import { useToast } from "./ui.tsx";

/**
 * Share one of your calendars, where its server offers it (Nextcloud does; core sharing.rs): with people and groups on
 * the same server, and as a public link. Each part shows only when the server says the calendar allows it.
 */

interface Sharee { href: string; name: string; write: boolean }
interface Sharing {
  canShare: boolean; canPublish: boolean; sharees: Sharee[];
  publicUrl: string | null; subscribeUrl: string | null; pageUrl: string | null; embedUrl: string | null;
}
interface Principal { href: string; name: string; email: string; group: boolean }

const copy = (text: string, toast: ReturnType<typeof useToast>) =>
  navigator.clipboard.writeText(text).then(() => toast({ kind: "success", message: t("Copied") })).catch(() => toast({ kind: "error", message: t("Could not copy") }));

export function ShareCalendar({ calendar, onClose }: { calendar: { id: string; name: string }; onClose: () => void }) {
  const toast = useToast();
  const base = `/calendar/calendars/${calendar.id}`;
  const [s, setS] = useState<Sharing | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const [q, setQ] = useState("");
  const [found, setFound] = useState<Principal[]>([]);
  const [write, setWrite] = useState(false);
  useEffect(() => { api<Sharing>(`${base}/sharing`).then(setS).catch((e) => setErr(e.message)); }, [base]);
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  // people and groups as you type (from two letters), a moment after typing stops
  useEffect(() => {
    if (q.trim().length < 2) { setFound([]); return; }
    const timer = setTimeout(() => {
      api<Principal[]>(`${base}/sharees?q=${encodeURIComponent(q.trim())}`).then(setFound).catch(() => setFound([]));
    }, 250);
    return () => clearTimeout(timer);
  }, [q, base]);
  const run = async (path: string, body: object) => {
    setBusy(true); setErr("");
    try { setS(await api<Sharing>(`${base}/${path}`, { method: "POST", body: JSON.stringify(body) })); } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const shared = new Set(s?.sharees.map((x) => x.href));

  return (
    <div className="modal-backdrop" style={{ zIndex: 130 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal sm share-cal" role="dialog" aria-label={t("Share “{calendar}”", { calendar: calendar.name })}>
        <div className="modal-head"><b>{t("Share “{calendar}”", { calendar: calendar.name })}</b><span style={{ flex: 1 }} /><button type="button" className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body">
          {!s && !err && <span className="hint">{t("Loading…")}</span>}
          {s && !s.canShare && !s.canPublish && <p className="hint">{t("The calendar server doesn't offer sharing for this calendar.")}</p>}
          {s?.canShare && (
            <section className="share-cal-part">
              <h4>{t("People and groups")}</h4>
              <p className="hint">{t("They see it in their own calendar apps, on the same server.")}</p>
              {s.sharees.length === 0 && <span className="hint">{t("Not shared with anyone yet.")}</span>}
              {s.sharees.map((x) => (
                <div key={x.href} className="share-row">
                  <Icon name={x.href.includes("/groups/") || x.href.includes("/circles/") ? "users" : "user"} size={14} />
                  <span className="shrink"><b>{x.name}</b></span>
                  <select aria-label={t("Access for {name}", { name: x.name })} value={x.write ? "write" : "read"} disabled={busy} onChange={(e) => run("sharing", { href: x.href, write: e.target.value === "write" })}>
                    <option value="read">{t("Can view")}</option>
                    <option value="write">{t("Can edit")}</option>
                  </select>
                  <button type="button" className="btn sm ghost danger" disabled={busy} onClick={() => run("sharing", { href: x.href, remove: true })}>{t("Stop sharing")}</button>
                </div>
              ))}
              <div className="share-add">
                <input value={q} onChange={(e) => setQ(e.target.value)} placeholder={t("Name or email address")} aria-label={t("Find people or groups")} />
                <select aria-label={t("Access")} value={write ? "write" : "read"} onChange={(e) => setWrite(e.target.value === "write")}>
                  <option value="read">{t("Can view")}</option>
                  <option value="write">{t("Can edit")}</option>
                </select>
              </div>
              {found.filter((p) => !shared.has(p.href)).length > 0 && (
                <div className="share-found" role="listbox" aria-label={t("People and groups found")}>
                  {found.filter((p) => !shared.has(p.href)).map((p) => (
                    <button type="button" key={p.href} role="option" aria-selected={false} className="share-found-row" disabled={busy} onClick={() => { setQ(""); setFound([]); run("sharing", { href: p.href, write }); }}>
                      <Icon name={p.group ? "users" : "user"} size={14} /> <b>{p.name}</b> {p.email && <span className="hint">{p.email}</span>}{p.group && <span className="hint">{t("group")}</span>}
                    </button>
                  ))}
                </div>
              )}
            </section>
          )}
          {s?.canPublish && (
            <section className="share-cal-part">
              <h4>{t("Public link")}</h4>
              <label className="check-row">
                <input type="checkbox" checked={!!s.publicUrl} disabled={busy} onChange={(e) => run("publish", { on: e.target.checked })} />
                <span>{t("Anyone with the link can see this calendar")} <span className="hint">{t("read-only, with all event details")}</span></span>
              </label>
              {s.publicUrl && (
                <div className="share-links">
                  {s.pageUrl && <LinkRow label={t("Web page")} value={s.pageUrl} onCopy={(v) => copy(v, toast)} />}
                  {s.subscribeUrl && <LinkRow label={t("Address to subscribe to")} value={s.subscribeUrl} onCopy={(v) => copy(v, toast)} />}
                  {s.embedUrl && <LinkRow label={t("Embed in a web page")} value={`<iframe width="400" height="215" src="${s.embedUrl}"></iframe>`} onCopy={(v) => copy(v, toast)} />}
                </div>
              )}
            </section>
          )}
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span /><div className="row"><button type="button" className="btn" onClick={onClose}>{t("Close")}</button></div></div>
      </div>
    </div>
  );
}

function LinkRow({ label, value, onCopy }: { label: string; value: string; onCopy: (v: string) => void }) {
  return (
    <div className="share-link">
      <span className="hint">{label}</span>
      <input readOnly value={value} aria-label={label} onFocus={(e) => e.target.select()} />
      <button type="button" className="btn sm" onClick={() => onCopy(value)}><Icon name="copy" size={13} /> {t("Copy")}</button>
    </div>
  );
}

interface BookingPage { name: string; description: string; minutes: number | null; public: boolean; url: string }
interface Booking { nextcloudId: string; label: string; pages: BookingPage[]; manageUrl: string }

/**
 * Settings › Calendars and contacts: your booking pages (appointments) in Nextcloud's Calendar app, to copy and send.
 * Shown only when a connected Nextcloud has the Calendar app; they are made and changed there.
 */
export function BookingPages() {
  const toast = useToast();
  const [list, setList] = useState<Booking[] | null>(null);
  useEffect(() => { api<Booking[]>("/calendar/booking").then(setList).catch(() => setList([])); }, []);
  if (!list?.length) return null;
  return (
    <section className="card">
      <h3>{t("Booking pages")}</h3>
      <p className="hint">{t("Pages where others can book a time with you, from your free time in the calendar. Made and changed in Nextcloud's Calendar app; copy a link here to send it.")}</p>
      {list.map((b) => (
        <div key={b.nextcloudId} className="booking">
          {list.length > 1 && <h4>{b.label}</h4>}
          {b.pages.length === 0 && <span className="hint">{t("No booking pages yet.")}</span>}
          {b.pages.map((p) => (
            <div key={p.url} className="share-row">
              <Icon name="calendar" size={14} />
              <span className="shrink"><b>{p.name}</b>{p.minutes ? <span className="hint"> · {t("{count} min", { count: p.minutes })}</span> : null}{!p.public && <span className="hint"> · {t("only with the link")}</span>}</span>
              <button type="button" className="btn sm" onClick={() => copy(p.url, toast)}><Icon name="copy" size={13} /> {t("Copy link")}</button>
            </div>
          ))}
          <a className="btn sm ghost" href={b.manageUrl} target="_blank" rel="noreferrer"><Icon name="popOut" size={13} /> {t("Manage in Nextcloud")}</a>
        </div>
      ))}
    </section>
  );
}
