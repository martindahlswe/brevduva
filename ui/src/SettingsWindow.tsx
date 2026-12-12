import { useCallback, useEffect, useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Settings, type SettingsPage } from "./Settings.tsx";
import { confirmDiscard } from "./settingsKit.tsx";
import { useDialog } from "./ui.tsx";
import { desktop } from "./embed.ts";
import { settingsChannel, type SettingsNote } from "./popout.ts";
import { t, useLang } from "./i18n.ts";

/**
 * Settings as a window of its own (the desktop app: popout.ts openSettingsWindow). The page is Settings and nothing else;
 * what changes in the accounts is told to the app's window, which reloads them. Preferences are in localStorage, which
 * the app's window follows by itself.
 */
export function SettingsWindow({ initial }: { initial: SettingsPage }) {
  const dialog = useDialog();
  const lang = useLang();
  const [page, setPage] = useState<SettingsPage>(initial);
  const [accounts, setAccounts] = useState<AccountSummary[] | null>(null);
  const [err, setErr] = useState("");
  const load = useCallback(() => api<AccountSummary[]>("/accounts").then(setAccounts).catch((e) => setErr(e.message)), []);
  const tell = (n: SettingsNote) => { const ch = settingsChannel(); ch.postMessage(n); ch.close(); };

  useEffect(() => { load(); }, [load]);
  useEffect(() => { document.documentElement.classList.add("settings-solo-page"); document.title = t("Settings"); }, [lang]);
  // the app asks for another page: show it, and come to the front
  useEffect(() => {
    const ch = settingsChannel();
    ch.onmessage = (e: MessageEvent<SettingsNote>) => { if (e.data.type === "show") { setPage(e.data.page); desktop?.focusWindow?.(); window.focus(); } };
    return () => ch.close();
  }, []);
  // Esc closes the window, asking first if something isn't saved (as Esc closes Settings in the app)
  useEffect(() => {
    const h = async (e: KeyboardEvent) => { if (e.key === "Escape" && !e.defaultPrevented && await confirmDiscard(dialog)) window.close(); };
    window.addEventListener("keydown", h);
    return () => window.removeEventListener("keydown", h);
  }, [dialog]);

  if (err) return <div className="compose-solo-note"><p>{err}</p><button className="btn" onClick={() => window.close()}>{t("Close")}</button></div>;
  if (!accounts) return null;
  return (
    <main className="modal settings-modal settings-solo" aria-label={t("Settings")}>
      <div className="settings-solo-drag" data-tauri-drag-region aria-hidden="true" />
      <Settings accounts={accounts} page={page} onPage={setPage}
        onChanged={() => { load(); tell({ type: "changed" }); }}
        onAdded={(a) => { load(); tell({ type: "added", id: a.id }); }}
        onRemoved={() => { setPage({ kind: "reading" }); load(); tell({ type: "changed" }); }} />
    </main>
  );
}
