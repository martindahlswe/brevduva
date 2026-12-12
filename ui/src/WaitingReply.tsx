import { useEffect } from "react";
import { t } from "./i18n.ts";
import { Icon } from "./icons.tsx";
import { whenLabel } from "./schedule.tsx";
import { fmtShortDate } from "./format.ts";
import { cancelReminder, remindMe, type FollowUp } from "./followUps.ts";
import { useToast } from "./ui.tsx";

/**
 * Sent messages waiting for a reply ("Remind me if no reply"), soonest first. A reply cancels a reminder by itself; one
 * that comes due puts the message back in the Inbox, unread. Each can be opened or cancelled here.
 */
export function WaitingReply({ items, onOpen, onClose }: { items: FollowUp[]; onOpen: (messageId: string) => void; onClose: () => void }) {
  const toast = useToast();
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); e.preventDefault(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  const cancel = async (f: FollowUp) => {
    try {
      await cancelReminder(f.id);
      // an overdue one comes back due in a minute (a time already past is refused), so it still goes off now
      const again = f.messageId ? async () => { try { await remindMe(f.messageId!, new Date(Math.max(Date.parse(f.due), Date.now() + 60_000))); } catch (e: any) { toast({ message: e.message, kind: "error" }); } } : undefined;
      toast({ message: t("Reminder cancelled"), action: again ? { label: t("Undo"), run: again } : undefined });
    } catch (e: any) { toast({ message: e.message, kind: "error" }); }
  };
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal md" role="dialog" aria-label={t("Waiting for reply")}>
        <div className="modal-head"><b>{t("Waiting for reply")}</b><span style={{ flex: 1 }} /><button className="btn icon sm ghost" aria-label={t("Close")} onClick={onClose}><Icon name="x" /></button></div>
        <div className="modal-body" style={{ gap: 0 }}>
          {items.length === 0 && <p className="hint">{t("No message is waiting for a reply. Choose “Remind me if no reply” when you write one, or on a message you sent.")}</p>}
          {items.map((f) => (
            <div className="list-row" key={f.id}>
              <div className="list-row-title"><Icon name="bell" size={15} /><b>{f.subject || t("(no subject)")}</b></div>
              <div className="hint">
                {f.to.length > 0 && <>{t("To {recipients}", { recipients: f.to.join(", ") })} · </>}{t("sent {date}", { date: fmtShortDate(new Date(f.sentAt)) })} · {+new Date(f.due) <= Date.now() ? t("back in your Inbox now if nobody replies") : t("back in your Inbox {when} if nobody replies", { when: whenLabel(new Date(f.due)) })}
              </div>
              <div className="row list-row-actions">
                {f.messageId && <button className="btn sm" onClick={() => { onOpen(f.messageId!); onClose(); }}>{t("Open")}</button>}
                <button className="btn sm ghost danger" onClick={() => cancel(f)}>{t("Cancel reminder")}</button>
              </div>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
