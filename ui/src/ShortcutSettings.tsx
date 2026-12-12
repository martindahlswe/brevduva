import { Fragment, useEffect, useRef, useState } from "react";
import { customShortcuts, resetAllShortcuts, setShortcuts, useKeyMap } from "./commands.ts";
import { CUSTOMIZABLE, comboFromEvent, conflictsOf, describeConflict, allConflicts, COMMAND } from "./shortcuts.ts";
import { Keys } from "./Help.tsx";
import { useDialog } from "./ui.tsx";
import { useSaved } from "./settingsKit.tsx";
import { usePref } from "./prefs.ts";

const GROUPS = ["Move around", "Go to", "Act on messages", "Views and windows"];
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
    saved(keys === null ? "Shortcut reset" : "Saved");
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
    const ok = await dialog.confirm({ title: "Reset every shortcut?", message: "All commands get their original shortcuts back.", confirmLabel: "Reset all" });
    if (ok) { resetAllShortcuts(); saved("Shortcuts reset"); }
  };

  return (
    <div className="shortcut-settings">
      {all.length > 0 && <div className="note warning" role="status">{all.length === 1 ? "One shortcut clashes" : `${all.length} shortcuts clash`} with another: only one of them can work. Change one of them.</div>}
      {GROUPS.map((g) => (
        <div key={g} className="sc-group" role="group" aria-label={g}>
          <h4>{g}</h4>
          <ul className="sc-list">
            {CUSTOMIZABLE.filter((d) => d.group === g).map((d) => {
              const keys = map[d.id] ?? [];
              const rec = recording === d.id;
              const clashes = conflictsOf(d.id, map);
              return (
                <li key={d.id} className={`sc-row${rec ? " recording" : ""}`}>
                  <span className="sc-label">{d.label}{custom[d.id] && <span className="hint"> (changed)</span>}</span>
                  <span className="sc-keys" aria-live={rec ? "polite" : undefined}>
                    {rec ? (pressed.length ? <Keys list={[pressed.join(" ")]} /> : <span className="hint">Press the new shortcut… (Esc to cancel)</span>)
                      : keys.length || d.native?.length ? <Keys list={[...keys, ...(d.native ?? [])]} /> : <span className="hint">None</span>}
                  </span>
                  <span className="sc-actions">
                    {rec ? <>
                      <button type="button" className="btn sm" onClick={() => finish(d.id, [])}>No shortcut</button>
                      <button type="button" className="btn sm ghost" onClick={() => { setRecording(null); setPressed([]); }}>Cancel</button>
                    </> : <>
                      <button type="button" className="btn sm" aria-label={`Change the shortcut for ${d.label}`} onClick={() => { setPressed([]); setRecording(d.id); }}>Change</button>
                      {custom[d.id] && <button type="button" className="btn sm ghost" aria-label={`Reset the shortcut for ${d.label}`} onClick={() => finish(d.id, null)}>Reset</button>}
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
      <p className="hint">Shortcuts in the app's menu (such as <Keys list={COMMAND.get("goSettings")?.native ?? []} />) and the composer's own keys (<Keys list={COMMAND.get("link")?.keys ?? []} /> there inserts a link) stay as they are, as do Calendar's and Contacts'. {(map.help?.length ?? 0) > 0 && <><Keys list={map.help!.slice(0, 1)} /> shows them all.</>}</p>
      <div><button type="button" className="btn" disabled={!Object.keys(custom).length} onClick={resetAll}>Reset all shortcuts</button></div>
    </div>
  );
}
