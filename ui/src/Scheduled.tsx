import { useEffect } from "react";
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
    try { await api(`/outbox/${id}/${what}`, { method: "POST" }); toast({ message: what === "cancel" ? "Cancelled. The message stays in your Drafts." : "Sending now…", kind: "success" }); }
    catch (e: any) { toast({ message: e.message, kind: "error" }); }
    onChange();
  };
  const discard = async (o: ScheduledItem) => {
    const ok = await dialog.confirm({ title: "Discard this message?", message: `“${o.subject || "(no subject)"}” is deleted without being sent. This cannot be undone.`, confirmLabel: "Discard message", danger: true });
    if (!ok) return;
    try { await api(`/outbox/${o.id}`, { method: "DELETE" }); toast({ message: "Message discarded" }); }
    catch (e: any) { toast({ kind: "error", message: `Not discarded: ${e.message}` }); }
    onChange();
  };
  const failed = items.filter((o) => o.status === "failed"), retrying = items.filter((o) => o.status !== "failed" && o.retry);
  const scheduled = items.filter((o) => o.status !== "failed" && !o.retry);
  const title = failed.length || retrying.length ? "Outbox" : "Scheduled messages";
  const head = (text: string) => <div className="hint" style={{ fontWeight: 600, padding: "10px 0 2px" }}>{text}</div>;
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal md" role="dialog" aria-label={title}>
        <div className="modal-head"><b>{title}</b><span style={{ flex: 1 }} /><button className="btn icon sm ghost" aria-label="Close" onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body" style={{ gap: 0 }}>
          {items.length === 0 && <p className="hint">Nothing is waiting to be sent.</p>}
          {failed.length > 0 && head("Not sent")}
          {failed.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="alert" size={15} /><b>{o.subject || "(no subject)"}</b></div>
              <div className="hint">To {o.to.join(", ")}</div>
              <div>{o.error ?? "It could not be sent."}</div>
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>Try again</button><button className="btn sm ghost danger" onClick={() => discard(o)}>Discard…</button></div>
            </div>
          ))}
          {retrying.length > 0 && head("Not sent yet")}
          {retrying.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="refresh" size={15} /><b>{o.subject || "(no subject)"}</b></div>
              <div className="hint">To {o.to.join(", ")} · {retryLabel(o)}</div>
              {o.error && <div className="hint">{o.error}</div>}
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>Send now</button><button className="btn sm ghost danger" onClick={() => act(o.id, "cancel")}>Cancel</button></div>
            </div>
          ))}
          {scheduled.length > 0 && (failed.length > 0 || retrying.length > 0) && head("Scheduled")}
          {scheduled.map((o) => (
            <div className="list-row" key={o.id}>
              <div className="list-row-title"><Icon name="clock" size={15} /><b>{o.subject || "(no subject)"}</b></div>
              <div className="hint">To {o.to.join(", ")} · sends {whenLabel(new Date(o.sendAt))}</div>
              <div className="row list-row-actions"><button className="btn sm" onClick={() => act(o.id, "send-now")}>Send now</button><button className="btn sm ghost danger" onClick={() => act(o.id, "cancel")}>Cancel</button></div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
