import { Component, useEffect, useState, type ErrorInfo, type ReactNode } from "react";
import { api } from "./api.ts";
import { usePref } from "./prefs.ts";
import { IconButton } from "./ui.tsx";
import { t } from "./i18n.ts";

/**
 * Crash reports, kept on this computer (core/src/crash.rs). Nothing is ever sent: the notice at the next start lets the
 * person read the report and, if they want, open a GitHub issue with it filled in, in their own browser, to check and
 * submit themselves.
 */
interface Pending { name: string; kind: "crash" | "background" | "page"; text: string; githubUrl: string }

/** What blanked a window: "Something went wrong" with Reload, and the error written down as a crash report. */
export class ErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() { return { failed: true }; }
  componentDidCatch(error: unknown, info: ErrorInfo) {
    const e = error instanceof Error ? error : new Error(String(error));
    const stack = `${e.stack ?? ""}\n\nComponents:${info.componentStack ?? ""}`;
    api("/crash-report", { method: "POST", body: JSON.stringify({ message: `${e.name}: ${e.message}`, stack }) }).catch(() => {});
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="crash-page" role="alert">
        <h2>{t("Something went wrong")}</h2>
        <p className="hint">{t("This window ran into a problem. A report was saved on this computer; nothing was sent.")}</p>
        <button className="btn primary" onClick={() => location.reload()}>{t("Reload")}</button>
      </div>
    );
  }
}

/** At the start: the report left by the last run, unless the person said not to offer them. */
export function CrashNotice() {
  const [offer] = usePref("offerCrashReports");
  const [report, setReport] = useState<Pending | null>(null);
  const [viewing, setViewing] = useState(false);
  useEffect(() => {
    if (!offer) { setReport(null); return; }
    let live = true;
    api<Pending | null>("/crash-report").then((r) => { if (live) setReport(r); }).catch(() => {});
    return () => { live = false; };
  }, [offer]);
  useEffect(() => {
    if (!viewing) return;
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); setViewing(false); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [viewing]);
  if (!report) return null;
  const done = () => {
    api("/crash-report/handled", { method: "POST", body: JSON.stringify({ name: report.name }) }).catch(() => {});
    setReport(null); setViewing(false);
  };
  const title = report.kind === "crash" ? t("Brevduva closed unexpectedly last time") : t("Brevduva ran into a problem last time");
  return (
    <>
      <div className="crash-notice" role="status">
        <div className="crash-notice-text">
          <b>{title}</b>
          <span className="hint">{t("A report was saved on this computer. Nothing is sent unless you choose to report it.")}</span>
        </div>
        <div className="crash-notice-actions">
          <button className="btn sm" onClick={() => setViewing(true)}>{t("View report")}</button>
          <a className="btn sm" href={report.githubUrl} target="_blank" rel="noreferrer noopener" onClick={done}>{t("Report on GitHub")}</a>
          <button className="btn sm ghost" onClick={done}>{t("Dismiss")}</button>
        </div>
      </div>
      {viewing && (
        <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && setViewing(false)}>
          <div className="modal lg" role="dialog" aria-label={t("Crash report")}>
            <div className="modal-head"><b>{t("Crash report")}</b><span style={{ flex: 1 }} /><IconButton icon="x" label={t("Close")} hint="Esc" onClick={() => setViewing(false)} /></div>
            <p className="hint">{t("This is the exact text. Mail addresses, subjects, links and server names were taken out. Report on GitHub opens it in your browser for you to check and submit.")}</p>
            <pre className="crash-text">{report.text}</pre>
          </div>
        </div>
      )}
    </>
  );
}
