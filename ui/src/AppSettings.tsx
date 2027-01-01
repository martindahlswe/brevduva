import { useCallback, useEffect, useState } from "react";
import { desktop, type AppState } from "./embed.ts";
import { LicencesDialog } from "./Help.tsx";
import { useRun } from "./settingsKit.tsx";
import { t, useLang } from "./i18n.ts";

/**
 * Settings → App and updates, on phones only: what a computer has in the app's menus and nowhere else (updates, the
 * default mail app, the system tray, the logs and data folders, reloading, the licences, Quit). Each does what its menu item does (main.rs
 * app_choice), so the two can't come to differ.
 */
export const hasAppSettings = () => !!desktop?.appState && !!desktop.appChoice;

// the app tells every window once; the page listens once, however often it is opened
const watching = new Set<(s: AppState) => void>();
desktop?.onAppState?.((s) => watching.forEach((fn) => fn(s)));

export function AppSettings() {
  const lang = useLang();
  const [s, setS] = useState<AppState | null>(null);
  const [licences, setLicences] = useState(false);
  const closeLicences = useCallback(() => setLicences(false), []);
  const { run, note, setErr } = useRun();
  useEffect(() => {
    watching.add(setS);
    return () => { watching.delete(setS); };
  }, []);
  // (the update button's words are the app's: asked for again in another language)
  useEffect(() => { desktop?.appState?.().then(setS).catch((e) => setErr(e?.message ?? String(e))); }, [lang, setErr]);
  if (!s) return note;
  const pick = (id: Parameters<NonNullable<NonNullable<typeof desktop>["appChoice"]>>[0]) => run(() => desktop!.appChoice!(id));
  return (
    <div className="stack">
      <section className="card">
        <h3>{t("Updates")}</h3>
        <div className="set-row">
          <span className="hint">{t("You have version {version}.", { version: s.version })}</span>
          <button className="btn" disabled={!s.canUpdate} onClick={() => pick("update")}>{s.update}</button>
        </div>
        <label className="check-row">
          <input type="checkbox" checked={s.auto} onChange={() => pick("auto")} />
          <span><b>{t("Check for updates automatically")}</b></span>
        </label>
      </section>
      <section className="card">
        <h3>{t("In the system")}</h3>
        <div className="set-row">
          <div><b>{t("Default mail app")}</b><span className="field-hint">{t("Email addresses you tap in other apps start a new message in Brevduva.")}</span></div>
          <button className="btn" onClick={() => pick("default")}>{t("Make default")}</button>
        </div>
        <label className="check-row">
          <input type="checkbox" checked={s.tray} onChange={() => pick("tray")} />
          <span><b>{desktop?.native?.platform === "darwin" ? t("Show in the menu bar") : t("Show in the system tray")}</b></span>
        </label>
      </section>
      <section className="card">
        <h3>{t("Troubleshooting")}</h3>
        <p className="hint">{t("For when something looks wrong.")}</p>
        <div className="app-buttons">
          <button className="btn" onClick={() => pick("reload")}>{t("Reload window")}</button>
          <button className="btn" onClick={() => pick("logs")}>{t("Open logs folder")}</button>
          <button className="btn" onClick={() => pick("data")}>{t("Show data folder")}</button>
        </div>
      </section>
      <section className="card">
        <h3>{t("About Brevduva")}</h3>
        <div className="app-buttons">
          <button className="btn" onClick={() => pick("github")}>{t("Brevduva on GitHub")}</button>
          <button className="btn" onClick={() => setLicences(true)}>{t("Open-source licences")}</button>
        </div>
      </section>
      <section className="card">
        <div className="set-row">
          <div><h3>{t("Quit Brevduva")}</h3><span className="field-hint">{t("New mail is not fetched until you open it again.")}</span></div>
          <button className="btn" onClick={() => pick("quit")}>{t("Quit")}</button>
        </div>
      </section>
      {note}
      {licences && <LicencesDialog onClose={closeLicences} />}
    </div>
  );
}
