/**
 * What a plain key does in Contacts now (Contacts.tsx): / searches, c is a new contact, e edits and Enter writes to the open
 * contact, and the up and down arrows open the next or the previous one.
 * With several contacts chosen the pane shows "N chosen", not the open contact: e and Enter would act on a contact that is
 * not shown, so they do nothing; an arrow lets go of the choice and moves on from the open contact, as an arrow does in
 * Finder and Mail (one item selected again). In the Duplicates view, or while chosen contacts are being merged, the list's
 * contacts are behind the merge panel, so neither does anything there.
 * Pure, tested in test/contactKeys.test.ts.
 */
export interface ContactKeyState {
  /** more than one contact chosen */
  many: boolean;
  /** the Duplicates view */
  dupView: boolean;
  /** chosen contacts being merged (the merge panel shows) */
  merging: boolean;
}
export type ContactKeyAct = "search" | "new" | "edit" | "write" | "down" | "up";

export function contactKey(key: string, s: ContactKeyState): { act: ContactKeyAct; clearChosen: boolean } | null {
  if (key === "/") return { act: "search", clearChosen: false };
  if (key === "c") return { act: "new", clearChosen: false };
  const hidden = s.dupView || s.merging; // the list's contacts are behind a merge panel
  if (key === "e" || key === "Enter") return hidden || s.many ? null : { act: key === "e" ? "edit" : "write", clearChosen: false };
  if (key === "ArrowDown" || key === "ArrowUp") return hidden ? null : { act: key === "ArrowDown" ? "down" : "up", clearChosen: s.many };
  return null;
}
