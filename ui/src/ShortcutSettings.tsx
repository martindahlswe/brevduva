import { Fragment, useEffect, useRef, useState } from "react";
import { customShortcuts, resetAllShortcuts, setShortcuts, useKeyMap } from "./commands.ts";
import { CUSTOMIZABLE, comboFromEvent, conflictsOf, describeConflict, allConflicts, COMMAND, COMMANDS, RESERVED, formatShortcut, isMac } from "./shortcuts.ts";
import { Keys } from "./Help.tsx";
import { useDialog } from "./ui.tsx";
import { useRun, useSaved } from "./settingsKit.tsx";
import { usePref } from "./prefs.ts";
import { api } from "./api.ts";
import { desktop } from "./embed.ts";
import { QUICK_DEFAULT, globalFromEvent, globalKeys, inAppForm } from "./globalShortcut.ts";
import { N_, serverText, t, tNode, tn } from "./i18n.ts";

/** The groups of shortcuts.ts, in this order (shown with t()). */
const GROUPS = [N_("Move around"), N_("Go to"), N_("Act on messages"), N_("Views and windows")];
/** How long to wait for the second key of a sequence ("g", then "i"). */
const NEXT_KEY = 900;

/**
 * Settings › Appearance and keyboard: every command with its shortcut. Click Change and press the new keys (a sequence
 * too: press them one after the other); clashes are shown under the command; Reset puts one or all back. Kept on this
 * computer, like the theme (prefs.ts), and used at once by the keys, the palette and the list of shortcuts.
 */
export function ShortcutSettings() {
  const map = useKeyMap();
  usePref("shortcuts"); // (re-render when changed in another window)
  const custom = customShortcuts();
  const dialog = useDialog();
  const saved = useSaved();
  const [recording, setRecording] = useState<string | null>(null);
  const [pressed, setPressed] = useState<string[]>([]);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const all = allConflicts(map);

  const finish = (id: string, keys: string[] | null) => {
    clearTimeout(timer.current);
    setRecording(null); setPressed([]);
    setShortcuts(id, keys);
    saved(keys === null ? t("Shortcut reset") : t("Saved"));
  };

  useEffect(() => {
    if (!recording) return;
    let seq: string[] = [];
    const h = (e: KeyboardEvent) => {
      if (e.key === "Tab") { clearTimeout(timer.current); setRecording(null); setPressed([]); return; } // (the focus moves on)
      e.preventDefault(); e.stopImmediatePropagation();
      if (e.key === "Escape" && !seq.length && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) { setRecording(null); setPressed([]); return; }
      const combo = comboFromEvent(e);
      if (!combo) return; // a modifier on its own: wait for the key
      seq = [...seq, combo];
      setPressed(seq);
      clearTimeout(timer.current);
      // with a modifier it is one key; otherwise wait a moment for a second one ("g i")
      if (seq.length >= 2 || /^(Mod|Alt)\+/.test(combo)) finish(recording, [seq.join(" ")]);
      else timer.current = setTimeout(() => finish(recording, [seq.join(" ")]), NEXT_KEY);
    };
    window.addEventListener("keydown", h, true);
    return () => { window.removeEventListener("keydown", h, true); clearTimeout(timer.current); };
  }, [recording]);

  const resetAll = async () => {
    const ok = await dialog.confirm({ title: t("Reset every shortcut?"), message: t("All commands get their original shortcuts back."), confirmLabel: t("Reset all") });
    if (ok) { resetAllShortcuts(); saved(t("Shortcuts reset")); }
  };

  return (
    <div className="shortcut-settings">
      {all.length > 0 && <div className="note warning" role="status">{tn("One shortcut clashes with another: only one of them can work. Change one of them.", "{count} shortcuts clash with another: only one of them can work. Change one of them.", all.length)}</div>}
      {GROUPS.map((g) => (
        <div key={g} className="sc-group" role="group" aria-label={t(g)}>
          <h4>{t(g)}</h4>
          <ul className="sc-list">
            {CUSTOMIZABLE.filter((d) => d.group === g).map((d) => {
              const keys = map[d.id] ?? [];
              const rec = recording === d.id;
              const clashes = conflictsOf(d.id, map);
              return (
                <li key={d.id} className={`sc-row${rec ? " recording" : ""}`}>
                  <span className="sc-label">{t(d.label)}{custom[d.id] && <span className="hint"> {t("(changed)")}</span>}</span>
                  <span className="sc-keys" aria-live={rec ? "polite" : undefined}>
                    {rec ? (pressed.length ? <Keys list={[pressed.join(" ")]} /> : <span className="hint">{t("Press the new shortcut… (Esc to cancel)")}</span>)
                      : keys.length || d.native?.length ? <Keys list={[...keys, ...(d.native ?? [])]} /> : <span className="hint">{t("No shortcut")}</span>}
                  </span>
                  <span className="sc-actions">
                    {rec ? <>
                      <button type="button" className="btn sm" onClick={() => finish(d.id, [])}>{t("No shortcut")}</button>
                      <button type="button" className="btn sm ghost" onClick={() => { setRecording(null); setPressed([]); }}>{t("Cancel")}</button>
                    </> : <>
                      <button type="button" className="btn sm" aria-label={t("Change the shortcut for {command}", { command: t(d.label) })} onClick={() => { setPressed([]); setRecording(d.id); }}>{t("Change")}</button>
                      {custom[d.id] && <button type="button" className="btn sm ghost" aria-label={t("Reset the shortcut for {command}", { command: t(d.label) })} onClick={() => finish(d.id, null)}>{t("Reset")}</button>}
                    </>}
                  </span>
                  {clashes.length > 0 && !rec && (
                    <span className="sc-clash" role="note">{clashes.map((x, i) => <Fragment key={i}>{i > 0 && " "}{describeConflict(x)}</Fragment>)}</span>
                  )}
                </li>
              );
            })}
          </ul>
        </div>
      ))}
      <p className="hint">{tNode("Shortcuts in the app's menu (such as {settings}) and the composer's own keys ({link} there inserts a link) stay as they are, as do Calendar's and Contacts'.", { settings: <Keys list={COMMAND.get("goSettings")?.native ?? []} />, link: <Keys list={COMMAND.get("link")?.keys ?? []} /> })} {(map.help?.length ?? 0) > 0 && tNode("{help} shows them all.", { help: <Keys list={map.help!.slice(0, 1)} /> })}</p>
      <div><button type="button" className="btn" disabled={!Object.keys(custom).length} onClick={resetAll}>{t("Reset all shortcuts")}</button></div>
    </div>
  );
}

type QuickCompose = { enabled: boolean; shortcut: string };
/** Shown with t(). */
const WAIT_HINT = { modifier: "", "needs-modifier": N_("Hold Ctrl, Alt or ⌘ (or the Windows key) with it."), unknown: N_("That key can't be used. Try a letter, a digit or F1–F12.") } as const;

/**
 * Desktop app, Settings › Appearance and keyboard: the system-wide shortcut that opens a new message from anywhere
 * (quick.rs), on or off, and its keys, recorded as the app's own shortcuts are. Kept by the service
 * (/api/desktop/quick-compose); the app registers it with the system after each change and says when the system refuses.
 */
export function QuickComposeSetting() {
  const [s, setS] = useState<QuickCompose | null>(null);
  const [status, setStatus] = useState<{ error: string | null; wayland: boolean } | null>(null);
  const [recording, setRecording] = useState(false);
  const [hint, setHint] = useState("");
  const { run, note, setErr } = useRun();
  const map = useKeyMap();
  const platform = desktop?.native?.platform ?? (isMac ? "darwin" : "");
  // whether the system-wide shortcut is paused for recording: then it is registered again however recording ends
  // (Settings closed, another tab, an error), not only by Save or Cancel
  const paused = useRef(false);
  const register = async (pause = false) => {
    paused.current = pause;
    try { setStatus((await desktop?.quickCompose?.(pause)) ?? null); } catch { /* an older app */ }
  };

  useEffect(() => {
    api<QuickCompose>("/desktop/quick-compose").then((q) => { setS(q); register(); }).catch((e) => setErr(e.message));
  }, [setErr]);

  const save = async (patch: Partial<QuickCompose> | { shortcut: null }) => {
    let next: QuickCompose | null = null;
    if (await run(async () => { next = await api<QuickCompose>("/desktop/quick-compose", { method: "PATCH", body: JSON.stringify(patch) }); }, t("Saved"))) setS(next);
    await register();
  };
  const stop = () => { setRecording(false); setHint(""); };
  const cancel = () => stop(); // (registered again as the recording ends, below)

  useEffect(() => {
    if (!recording) return;
    const h = (e: KeyboardEvent) => {
      if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) { cancel(); return; } // (the focus moves on)
      e.preventDefault(); e.stopImmediatePropagation();
      if (e.key === "Escape" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) { cancel(); return; }
      const got = globalFromEvent(e);
      if ("wait" in got) { setHint(WAIT_HINT[got.wait] ? t(WAIT_HINT[got.wait]) : ""); return; }
      paused.current = false; // (saving registers it)
      stop();
      save({ shortcut: got.combo });
    };
    window.addEventListener("keydown", h, true);
    return () => {
      window.removeEventListener("keydown", h, true);
      if (paused.current) register();
    };
  }, [recording]);

  if (!s) return note;
  const shown = (keys: string) => globalKeys(keys, platform).map((k, i) => <Fragment key={i}>{i > 0 && " "}<kbd>{k}</kbd></Fragment>);
  // the same keys in the app's own windows: the system-wide shortcut takes them first
  const local = s.enabled ? inAppForm(s.shortcut, platform === "darwin") : null;
  const clash = local && (COMMANDS.find((d) => [...(map[d.id] ?? []), ...(d.native ?? [])].includes(local))?.label ?? RESERVED[local]);
  return (
    <section className="card">
      <h3>{t("New message from anywhere")}</h3>
      <label className="check-row">
        <input type="checkbox" checked={s.enabled} onChange={(e) => save({ enabled: e.target.checked })} />
        <span><b>{t("Open a new message with a shortcut, from any app")}</b>
          <span className="field-hint">{platform === "darwin" ? t("Works while Brevduva is in the background or only in the menu bar.") : t("Works while Brevduva is in the background.")}</span></span>
      </label>
      {s.enabled && (
        <ul className="sc-list">
          <li className={`sc-row${recording ? " recording" : ""}`}>
            <span className="sc-label">{t("Shortcut")}{s.shortcut !== QUICK_DEFAULT && <span className="hint"> {t("(changed)")}</span>}</span>
            <span className="sc-keys" aria-live={recording ? "polite" : undefined}>
              {recording ? <span className="hint">{hint || t("Press the new shortcut… (Esc to cancel)")}</span> : shown(s.shortcut)}
            </span>
            <span className="sc-actions">
              {recording
                ? <button type="button" className="btn sm ghost" onClick={cancel}>{t("Cancel")}</button>
                : <>
                  <button type="button" className="btn sm" aria-label={t("Change the shortcut for a new message from anywhere")} onClick={() => { setHint(""); setRecording(true); register(true); }}>{t("Change")}</button>
                  {s.shortcut !== QUICK_DEFAULT && <button type="button" className="btn sm ghost" aria-label={t("Reset the shortcut for a new message from anywhere")} onClick={() => save({ shortcut: null })}>{t("Reset")}</button>}
                </>}
            </span>
            {!recording && clash && <span className="sc-clash" role="note">{t("{keys} is also “{command}” in Brevduva: this shortcut takes it first.", { keys: formatShortcut(local!), command: t(clash) })}</span>}
          </li>
        </ul>
      )}
      {s.enabled && !recording && status?.error && <div className="note error" role="alert">{serverText(status.error)}</div>}
      {status?.wayland && <p className="hint">{tNode("On Wayland, shortcuts for the whole desktop may not work: some desktops only pass them to apps through their own settings. If it doesn't work, add a shortcut in your desktop's keyboard settings that runs Brevduva with a {mailto} link.", { mailto: <code>mailto:</code> })}</p>}
      {note}
    </section>
  );
}
