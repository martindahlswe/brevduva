import { useEffect } from "react";
import { serverText, t } from "./i18n.ts";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import { retryLabel, type ScheduledItem } from "./outbox.ts";
import { whenLabel } from "./schedule.tsx";
import { useDialog, useToast } from "./ui.tsx";

export type { ScheduledItem };

/** Messages waiting for their send time or for another try, and ones that were not sent. They can be sent right away,
 *  cancelled or discarded. */
export function Scheduled({ items, onChange, onClose }: { items: ScheduledItem[]; onChange: () => void; onClose: () => void }) {
  const toast = useToast(), dialog = useDialog();
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  const act = async (id: string, what: "cancel" | "send-now") => {
    try { await api(`/outbox/${id}/${what}`, { method: "POST" }); toast({ message: what === "cancel" ? t("Cancelled. The message stays in your Drafts.") : t("Sending now…"), kind: "success" }); }
    catch (e: any) { toast({ message: e.message, kind: "error" }); }
    onChange();
  };
  const discard = async (o: ScheduledItem) => {
    const ok = await dialog.confirm({ title: t("Discard this message?"), message: t("“{subject}” is deleted without being sent. This cannot be undone.", { subject: o.subject || t("(no subject)") }), confirmLabel: t("Discard message"), danger: true });
    if (!ok) return;
    try { await api(`/outbox/${o.id}`, { method: "DELETE" }); toast({ message: t("Message discarded") }); }
    catch (e: any) { toast({ kind: "error", message: t("Not discarded: {error}", { error: e.message }) }); }
    onChange();
  };
  const failed = items.filter((o) => o.status === "failed"), retrying = items.filter((o) => o.status !== "failed" && o.retry);
  const scheduled = items.filter((o) => o.status !== "failed" && !o.retry);
  const title = failed.length || retrying.length ? t("Outbox") : t("Scheduled messages");
  const head = (text: string) => <div className="hint" style={{ fontWeight: 600, padding: "10px 0 2px" }}>{text}</div>;
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal md" role="dialog" aria-label={title}>
        <div className="modal-head"><b>{title}</b><span style={{ flex: 1 }} /><button className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body" style={{ gap: 0 }}>
          {items.length === 0 && <p className="hint">{t("Nothing is waiting to be sent.")}</p>}
          {failed.length > 0 && head(t("Not sent"))}
          {failed.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="alert" size={15} /><b>{o.subject || t("(no subject)")}</b></div>
              <div className="hint">{t("To {recipients}", { recipients: o.to.join(", ") })}</div>
              <div>{o.error ? serverText(o.error) : t("It could not be sent.")}</div>
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>{t("Try again")}</button><button className="btn sm ghost danger" onClick={() => discard(o)}>{t("Discard…")}</button></div>
            </div>
          ))}
          {retrying.length > 0 && head(t("Not sent yet"))}
          {retrying.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="refresh" size={15} /><b>{o.subject || t("(no subject)")}</b></div>
              <div className="hint">{t("To {recipients}", { recipients: o.to.join(", ") })} · {retryLabel(o)}</div>
              {o.error && <div className="hint">{serverText(o.error)}</div>}
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>{t("Send now")}</button><button className="btn sm ghost danger" onClick={() => act(o.id, "cancel")}>{t("Cancel")}</button></div>
            </div>
          ))}
          {scheduled.length > 0 && (failed.length > 0 || retrying.length > 0) && head(t("Scheduled"))}
          {scheduled.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="clock" size={15} /><b>{o.subject || t("(no subject)")}</b></div>
              <div className="hint">{t("To {recipients}", { recipients: o.to.join(", ") })} · {t("sends {when}", { when: whenLabel(new Date(o.sendAt)) })}</div>
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>{t("Send now")}</button><button className="btn sm ghost danger" onClick={() => act(o.id, "cancel")}>{t("Cancel")}</button></div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
