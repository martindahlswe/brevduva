import { useEffect, useRef, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Compose, type ComposeInit, type SentInfo } from "./Compose.tsx";
import { usePref } from "./prefs.ts";
import { t, useLang } from "./i18n.ts";
import { useToast } from "./ui.tsx";
import { sentToast, takeHandoff, tellChanged, tellSent } from "./popout.ts";

/**
 * The composer as a window of its own (popout.ts): the page is the composer and nothing else. Sent from here, the app's
 * window shows "Sending…" with Undo; when no app window is open, this one shows it, and closes when it is gone.
 */
export function ComposeWindow({ token }: { token: string }) {
  useLang();
  const toast = useToast();
  const [undoSend] = usePref("undoSend");
  const [accounts, setAccounts] = useState<AccountSummary[] | null>(null);
  const [err, setErr] = useState("");
  const [init, setInit] = useState<ComposeInit | null | undefined>(undefined); // undefined: on its way from the app
  const [round, setRound] = useState(0); // a new composer after Undo
  const [sending, setSending] = useState(false);
  const sent = useRef(false);
  const closeTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  useEffect(() => { takeHandoff(token).then(setInit); }, [token]);
  useEffect(() => { api<AccountSummary[]>("/accounts").then(setAccounts).catch((e) => setErr(e.message)); }, []);
  useEffect(() => { document.documentElement.classList.add("compose-solo-page"); }, []);

  const onSent = async (s: SentInfo) => {
    sent.current = true; setSending(true); document.title = t("Sending…");
    if (await tellSent(s)) { window.close(); return; }
    // no app window to show it: here, and the window closes once it has gone
    const ttl = sentToast(toast, s, (again) => { clearTimeout(closeTimer.current); sent.current = false; setSending(false); setInit({ ...again, signatureIn: true }); setRound((r) => r + 1); });
    closeTimer.current = setTimeout(() => window.close(), ttl + 1000);
  };
  const onClose = () => { if (!sent.current) window.close(); };

  if (init === undefined) return null;
  if (!init) return <div className="compose-solo-note"><p>{t("This message is no longer here. If it was saved, it is in Drafts.")}</p><button className="btn" onClick={() => window.close()}>{t("Close")}</button></div>;
  if (err) return <div className="compose-solo-note"><p>{err}</p><button className="btn" onClick={() => window.close()}>{t("Close")}</button></div>;
  if (!accounts) return null;
  if (sending) return <div className="compose-solo-note"><p>{t("Sending…")}</p></div>;
  return <Compose key={round} solo accounts={accounts} init={init} undoSeconds={undoSend} onSent={onSent} onClose={onClose} onChanged={tellChanged} />;
}
