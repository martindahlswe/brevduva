import { Fragment, useEffect } from "react";
import { IconButton } from "./ui.tsx";
import { MOD, settingsPath } from "./wording.ts";
import { COMMANDS, shortcutKeys } from "./shortcuts.ts";
import { useKeyMap } from "./commands.ts";
import { N_, t, tNode } from "./i18n.ts";

const K = ({ children }: { children: React.ReactNode }) => <kbd>{children}</kbd>;
type Group = { title: string; rows: [React.ReactNode, string][]; note?: string };

/** A command's shortcuts as keys: alternatives side by side, a sequence as "g then i". */
export function Keys({ list }: { list: string[] }) {
  return <>{list.map((k, n) => (
    <Fragment key={k}>{n > 0 && " "}{shortcutKeys(k).map((step, i) => <Fragment key={i}>{i > 0 && ` ${t("then")} `}{step.map((x, j) => <Fragment key={j}>{j > 0 && " "}<K>{x}</K></Fragment>)}</Fragment>)}</Fragment>
  ))}</>;
}
// the groups, from the one list of commands (shortcuts.ts), with the keys as they are set now
const MAIL_GROUPS = ["Move around", "Go to", "Act on messages", "Views and windows", "Writing"];
const NOTES: Record<string, string> = { "Act on messages": N_("With messages selected, these act on the selection.") };
const groupsOf = (names: string[], map: Record<string, string[]>): Group[] => names.map((title) => ({
  title: t(title), note: NOTES[title] && t(NOTES[title]),
  rows: COMMANDS.filter((d) => d.group === title && ((map[d.id]?.length ?? 0) > 0 || d.native?.length))
    .map((d): [React.ReactNode, string] => [<Keys list={[...(map[d.id] ?? []), ...(d.native ?? [])]} />, t(d.label)]),
})).filter((g) => g.rows.length);
const mouse = (): Group => ({ title: t("Mouse"), rows: [
  [<>{t("Right-click")}</>, t("More actions for what you click")], [<>{tNode("{key} + click", { key: <K>{MOD}</K> })}</>, t("Add or remove a message from the selection")], [<>{tNode("{key} + click", { key: <K>Shift</K> })}</>, t("Select a range in the list")],
  [<>{t("Drag")}</>, t("Drop messages on a folder to move them; files into the composer to attach")],
] });

const Cols = ({ groups }: { groups: Group[] }) => (
  <div className="help-cols">
    {groups.map((g) => (
      <div key={g.title}>
        <h4>{g.title}</h4>
        <dl className="shortcuts">{g.rows.map(([k, d], i) => <Fragment key={i}><dt>{k}</dt><dd>{d}</dd></Fragment>)}</dl>
        {g.note && <p className="hint help-note">{g.note}</p>}
      </div>
    ))}
  </div>
);

/** The keyboard shortcuts; Calendar and Contacts only where those views are (the desktop app). */
export function Help({ onClose, views }: { onClose: () => void; views?: boolean }) {
  const map = useKeyMap();
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal lg" role="dialog" aria-label={t("Keyboard shortcuts")}>
        <div className="modal-head"><b>{t("Keyboard shortcuts")}</b><span style={{ flex: 1 }} /><IconButton icon="x" label={t("Close")} hint="Esc" onClick={onClose} /></div>
        <p className="hint help-intro">{tNode("{palette} finds any command, folder, label or person. Right-click, the menu key or {keys} opens more actions for whatever has the focus. Shortcuts can be changed in {where}.", { palette: <Keys list={map.palette ?? []} />, keys: <><kbd>Shift</kbd> <kbd>F10</kbd></>, where: settingsPath(t("Appearance and keyboard")) })}</p>
        <Cols groups={[...groupsOf(MAIL_GROUPS, map), mouse()]} />
        {views && <><div className="help-divider" /><Cols groups={groupsOf(["Calendar", "Contacts", "Tasks"], map)} /></>}
      </div>
    </div>
  );
}
