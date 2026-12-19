// Small shared wording and the last undo (ui/src/wording.ts, ui/src/undoStack.ts), the attachment reminder's words and
// the provider presets of the setup form (ui/shared/src).
import { test, mock } from "node:test";
import assert from "node:assert/strict";
import { MOD, noLabelsYet, settingsPath, withMod } from "../ui/src/wording.ts";
import { clearLastUndo, runLastUndo, setLastUndo } from "../ui/src/undoStack.ts";
import { mentionsAttachment } from "../ui/shared/src/attachmentHint.ts";
import { presets } from "../ui/shared/src/presets.ts";

test("shortcut hints name the platform's modifier key", () => {
  // outside a Mac (as in these tests) the modifier is Ctrl
  assert.equal(MOD, /Mac|iPhone|iPad/.test(globalThis.navigator?.platform ?? "") ? "⌘" : "Ctrl");
  assert.equal(withMod("Enter"), `${MOD} Enter`);
});

test("where something is set is written with the Settings menu's names", () => {
  assert.equal(settingsPath(), "Settings");
  assert.equal(settingsPath("Work", "Labels and saved searches"), "Settings › Work › Labels and saved searches");
  assert.equal(settingsPath(undefined, "General"), "Settings › General");
  assert.equal(noLabelsYet({ name: "Work" }), "No labels yet: add them in Settings › Work › Labels and saved searches");
  assert.equal(noLabelsYet(), "No labels yet: add them in Settings › Labels and saved searches");
});

test("the last undoable action runs once, and not after five minutes", () => {
  mock.timers.enable({ apis: ["Date"], now: 1_000_000 });
  try {
    const runs: string[] = [];
    assert.equal(runLastUndo(), false);
    setLastUndo(() => runs.push("archive"));
    setLastUndo(() => runs.push("delete")); // the newer one is undone
    assert.equal(runLastUndo(), true);
    assert.equal(runLastUndo(), false);
    assert.deepEqual(runs, ["delete"]);

    setLastUndo(() => runs.push("move"));
    clearLastUndo();
    assert.equal(runLastUndo(), false);

    setLastUndo(() => runs.push("late"));
    mock.timers.tick(5 * 60_000);
    assert.equal(runLastUndo(), true); // just in time
    setLastUndo(() => runs.push("too late"));
    mock.timers.tick(5 * 60_000 + 1);
    assert.equal(runLastUndo(), false);
    assert.deepEqual(runs, ["delete", "late"]);
  } finally {
    mock.timers.reset();
  }
});

test("a mention of an attachment is found in several languages, as whole words", () => {
  for (const text of ["See the attached file", "Attachments: two", "Jag bifogar avtalet", "se bilagan", "Bilagorna kommer", "Anbei die Rechnung",
    "voir pièce jointe", "Vedlagt finner du", "in allegato", "liitteenä", "ATTACHED", "(enclosed)"]) {
    assert.ok(mentionsAttachment(text), text);
  }
  for (const text of ["", "Let's catch up", "unattached", "attachedness", "reattach", "bilagt", "detached", "attach2"]) {
    assert.ok(!mentionsAttachment(text), text);
  }
});

test("each provider preset has an IMAP and an SMTP server with a port", () => {
  assert.ok(Object.keys(presets).length >= 4);
  for (const [name, p] of Object.entries(presets)) {
    for (const [host, port] of [p.imap, p.smtp]) {
      assert.match(host, /^[a-z0-9.-]+\.[a-z]+$/, name);
      assert.ok([465, 587, 993].includes(port), `${name}: ${port}`);
    }
  }
  assert.deepEqual(presets["Fastmail"], { imap: ["imap.fastmail.com", 993], smtp: ["smtp.fastmail.com", 465] });
});
