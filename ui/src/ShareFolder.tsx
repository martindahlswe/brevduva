import { useEffect, useState } from "react";
import { api, folderName, type Folder } from "./api.ts";
import { Icon } from "./icons.tsx";
import { N_, t } from "./i18n.ts";

type Entry = { user: string; access: "read" | "write" | "other"; rights: string };
const ACCESS_LABEL = { read: N_("Can read"), write: N_("Can read and change"), other: N_("Custom rights") } as const;

/** Share one of your folders with other users of the same mail server (IMAP ACL). It appears for them under "Shared with you". */
export function ShareFolder({ folder, onClose }: { folder: Folder; onClose: () => void }) {
  const [list, setList] = useState<Entry[] | null>(null);
  const [user, setUser] = useState("");
  const [access, setAccess] = useState<"read" | "write">("read");
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const base = `/folders/${folder.id}/acl`;
  const load = () => api<Entry[]>(base).then(setList).catch((e) => { setErr(e.message); setList([]); });
  useEffect(() => { load(); }, []); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  const run = async (fn: () => Promise<unknown>) => {
    setBusy(true); setErr("");
    try { await fn(); await load(); } catch (e: any) { setErr(e.message); }
    setBusy(false);
  };
  const share = () => run(async () => { await api(base, { method: "PUT", body: JSON.stringify({ user: user.trim(), access }) }); setUser(""); });

  return (
    <div className="modal-backdrop" style={{ zIndex: 130 }} onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <form className="modal sm" role="dialog" aria-label={t("Share {folder}", { folder: folderName(folder) })} onSubmit={(e) => { e.preventDefault(); if (user.trim()) share(); }}>
        <div className="modal-head"><b>{t("Share “{folder}”", { folder: folderName(folder) })}</b><span style={{ flex: 1 }} /><button type="button" className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body">
          <p className="hint" style={{ margin: 0 }}>{t("The people you add, on the same mail server, see this folder in their sidebar. Use their user name on the mail server (usually their email address).")}</p>
          {list === null && <span className="hint">{t("Loading…")}</span>}
          {list && list.length === 0 && <span className="hint">{t("Not shared with anyone yet.")}</span>}
          {list && list.length > 0 && (
            <div className="list">
              {list.map((e) => (
                <div key={e.user} className="list-row">
                  <div className="list-row-main">
                    <div className="list-row-title"><b>{e.user}</b> <span className="hint">{t(ACCESS_LABEL[e.access])}{e.access === "other" ? ` (${e.rights})` : ""}</span></div>
                    <div className="row list-row-actions">
                      {e.access !== "write" && <button type="button" className="btn sm" disabled={busy} onClick={() => run(() => api(base, { method: "PUT", body: JSON.stringify({ user: e.user, access: "write" }) }))}>{t("Allow changes")}</button>}
                      {e.access !== "read" && <button type="button" className="btn sm" disabled={busy} onClick={() => run(() => api(base, { method: "PUT", body: JSON.stringify({ user: e.user, access: "read" }) }))}>{t("Read only")}</button>}
                      <button type="button" className="btn sm danger" disabled={busy} onClick={() => run(() => api(`${base}/${encodeURIComponent(e.user)}`, { method: "DELETE" }))}>{t("Stop sharing")}</button>
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}
          <div className="row" style={{ alignItems: "stretch" }}>
            <input aria-label={t("User to share with")} placeholder="colleague@example.com" value={user} onChange={(e) => setUser(e.target.value)} style={{ flex: 1 }} autoFocus />
            <select aria-label={t("Access")} value={access} onChange={(e) => setAccess(e.target.value as "read" | "write")} style={{ flex: "0 0 auto", width: "auto" }}>
              <option value="read">{t("Can read")}</option>
              <option value="write">{t("Can read and change")}</option>
            </select>
          </div>
          <span className="hint">{t("\"Can read and change\" lets them mark, add, move and delete messages in this folder. Neither lets them share it further.")}</span>
          {err && <div className="note error">{err}</div>}
        </div>
        <div className="modal-foot"><span /><div className="row"><button type="button" className="btn" onClick={onClose}>{t("Close")}</button><button className="btn primary" disabled={busy || !user.trim()}>{t("Share")}</button></div></div>
      </form>
    </div>
  );
}
