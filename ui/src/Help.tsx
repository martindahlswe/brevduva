import { Fragment, useEffect } from "react";
import { IconButton } from "./ui.tsx";
import { MOD } from "./wording.ts";

const K = ({ children }: { children: React.ReactNode }) => <kbd>{children}</kbd>;
type Group = { title: string; rows: [React.ReactNode, string][]; note?: string };

const MAIL: Group[] = [
  { title: "Move around", rows: [
    [<><K>j</K> <K>k</K></>, "Next / previous message"], [<K>Enter</K>, "Open the message"], [<K>Esc</K>, "Close the message, clear the selection or search"],
    [<K>/</K>, "Search"], [<><K>g</K> then <K>i</K></>, "Go to Inbox"], [<><K>g</K> then <K>s</K></>, "Go to Sent"], [<><K>g</K> then <K>d</K></>, "Go to Drafts"],
    [<><K>g</K> then <K>a</K></>, "Go to Archive"], [<><K>g</K> then <K>t</K></>, "Go to Trash"], [<><K>g</K> then <K>j</K></>, "Go to Junk"],
    [<><K>[</K> <K>]</K></>, "Previous / next Inbox tab (split inbox)"], [<K>?</K>, "This list"],
  ] },
  { title: "Act on messages", note: "With messages selected, these act on the selection.", rows: [
    [<K>c</K>, "Write a new message"], [<><K>r</K> <K>a</K></>, "Reply, reply all"], [<K>l</K>, "Reply to the mailing list"], [<K>f</K>, "Forward"],
    // in the order of the message toolbar: Archive, Delete, Spam | read/unread, Star, Snooze, Mute | Move to
    [<K>e</K>, "Archive"], [<><K>#</K> <K>Delete</K></>, "Delete"], [<K>!</K>, "Report spam"],
    [<><K>Shift</K> <K>I</K></>, "Mark as read"], [<K>u</K>, "Mark as unread"], [<K>s</K>, "Star or unstar"], [<K>b</K>, "Snooze"], [<K>m</K>, "Mute or unmute the conversation"],
    [<K>v</K>, "Move to"],
    [<K>x</K>, "Select or deselect"], [<><K>Shift</K> <K>↓</K> <K>↑</K></>, "Extend the selection"], [<><K>{MOD}</K> <K>A</K></>, "Select all loaded"], [<K>z</K>, "Undo the last action"],
  ] },
  { title: "Writing", rows: [
    [<><K>{MOD}</K> <K>Enter</K></>, "Send"], [<><K>{MOD}</K> <K>S</K></>, "Save the draft"], [<><K>{MOD}</K> <K>B</K> <K>I</K> <K>U</K></>, "Bold, italic, underline"],
    [<><K>{MOD}</K> <K>K</K></>, "Insert a link"], [<><K>{MOD}</K> <K>Shift</K> <K>7</K> <K>8</K></>, "Numbered, bulleted list"], [<><K>{MOD}</K> <K>Shift</K> <K>B</K></>, "Quote"],
    [<><K>{MOD}</K> <K>Z</K></>, "Undo"], [<K>Esc</K>, "Close (asks whether to save the draft)"],
  ] },
  { title: "Mouse", rows: [
    [<>Right-click</>, "More actions for what you click"], [<><K>{MOD}</K> + click</>, "Add or remove a message from the selection"], [<><K>Shift</K> + click</>, "Select a range in the list"],
    [<>Drag</>, "Drop messages on a folder to move them; files into the composer to attach"],
  ] },
];
const DESKTOP: Group[] = [
  { title: "Calendar", rows: [
    [<K>t</K>, "Today"], [<><K>j</K> <K>k</K> <K>←</K> <K>→</K></>, "Next / previous period"], [<><K>d</K> <K>w</K> <K>m</K> <K>a</K></>, "Day, week, month, agenda"],
    [<K>c</K>, "New event"], [<><K>#</K> <K>Delete</K></>, "Delete the open event (asks first)"], [<K>Esc</K>, "Close the event"],
  ] },
  { title: "Contacts", rows: [
    [<><K>↑</K> <K>↓</K></>, "Next / previous contact"], [<K>/</K>, "Search contacts"], [<K>c</K>, "New contact"], [<K>e</K>, "Edit the contact"], [<K>Enter</K>, "Write to them"],
  ] },
];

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
  useEffect(() => {
    const h = (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); onClose(); } };
    window.addEventListener("keydown", h, true);
    return () => window.removeEventListener("keydown", h, true);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="modal lg" role="dialog" aria-label="Keyboard shortcuts">
        <div className="modal-head"><b>Keyboard shortcuts</b><span style={{ flex: 1 }} /><IconButton icon="x" label="Close" hint="Esc" onClick={onClose} /></div>
        <p className="hint help-intro">Right-click, the menu key or <kbd>Shift</kbd> <kbd>F10</kbd> opens more actions for whatever has the focus.</p>
        <Cols groups={MAIL} />
        {views && <><div className="help-divider" /><Cols groups={DESKTOP} /></>}
      </div>
    </div>
  );
}
