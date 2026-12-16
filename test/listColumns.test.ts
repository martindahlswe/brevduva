// The message list's columns (ui/src/listColumns.ts): what is stored is checked (anything broken gives the defaults),
// the grid template the header and rows share, and resizing, hiding and reordering.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  COLS, DEFAULT_COLS, DEFAULT_SHOW, MAX_WIDTH, colWidth, moveCol, moveColTo, parseCols, parseShow, recipientsText, resetWidth, setWidth, showsRecipients, shownCols, stringifyCols, tableTemplate, toggleCol,
} from "../ui/src/listColumns.ts";

test("nothing stored, or something broken, gives the default columns", () => {
  for (const raw of [null, "", "nonsense", "[]", "42", "null", '{"order":[]}', '{"order":["to","cc"]}', '{"order":"from"}']) assert.deepEqual(parseCols(raw), DEFAULT_COLS, String(raw));
  assert.deepEqual(shownCols(parseCols("")), ["attach", "from", "subject", "labels", "date", "size"]);
});

test("a stored choice is kept; unknown columns go, missing ones come back, Subject can't be hidden", () => {
  const c = parseCols(JSON.stringify({ order: ["date", "from", "to", "subject", "date"], hidden: ["subject", "size", "bogus"], widths: {} }));
  // "to" dropped, the second "date" too; the saved order kept, the missing ones each back after the column they follow by default
  assert.deepEqual(c.order, ["attach", "date", "size", "from", "subject", "labels", "account", "folder"]);
  assert.equal(c.order.length, Object.keys(COLS).length); // the rest added back
  assert.deepEqual(c.hidden, ["size"]);
  // an old value without `hidden` hides what the default hides
  assert.deepEqual(parseCols('{"order":["from","subject"]}').hidden, DEFAULT_COLS.hidden);
});

test("stored widths are clamped; Subject and fixed columns have none", () => {
  const c = parseCols(JSON.stringify({ order: DEFAULT_COLS.order, hidden: [], widths: { from: 5, date: 99999, size: "60", subject: 300, attach: 40, labels: 130.6, nope: 1 } }));
  assert.deepEqual(c.widths, { from: COLS.from.min, date: MAX_WIDTH, labels: 131 });
});

test("the template: the star, then each column shown in order; Subject takes the rest", () => {
  assert.equal(tableTemplate(DEFAULT_COLS), "16px 16px 200px minmax(0, 1fr) 120px 110px 64px");
  let c = setWidth(DEFAULT_COLS, "from", 260);
  c = toggleCol(c, "labels");
  c = toggleCol(c, "account");
  c = moveColTo(c, "date", "from", "before");
  assert.equal(tableTemplate(c), "16px 16px 110px 260px minmax(0, 1fr) 120px 64px");
  assert.deepEqual(shownCols(c), ["attach", "date", "from", "subject", "account", "size"]);
});

test("resizing: kept within the column's limits, double-click goes back to the default", () => {
  const narrow = setWidth(DEFAULT_COLS, "date", 10);
  assert.equal(colWidth(narrow, "date"), COLS.date.min);
  assert.equal(colWidth(resetWidth(narrow, "date"), "date"), COLS.date.width);
  assert.equal(colWidth(setWidth(DEFAULT_COLS, "size", 5000), "size"), MAX_WIDTH);
  assert.deepEqual(parseCols(stringifyCols(narrow)), narrow); // saved and read back
});

test("hiding and reordering", () => {
  assert.equal(toggleCol(DEFAULT_COLS, "subject"), DEFAULT_COLS);
  assert.ok(toggleCol(DEFAULT_COLS, "size").hidden.includes("size"));
  assert.ok(!toggleCol(DEFAULT_COLS, "account").hidden.includes("account"));
  assert.deepEqual(moveCol(DEFAULT_COLS, "from", -1).order.slice(0, 2), ["from", "attach"]);
  assert.equal(moveCol(DEFAULT_COLS, "attach", -1), DEFAULT_COLS); // already first
  assert.equal(moveCol(DEFAULT_COLS, "size", 1), DEFAULT_COLS); // already last
  assert.deepEqual(moveColTo(DEFAULT_COLS, "size", "from", "after").order.slice(0, 3), ["attach", "from", "size"]);
});

test("each layout's row fields: defaults, and a broken value per field", () => {
  for (const raw of [null, "", "{", "[]", "7"]) assert.deepEqual(parseShow(raw), DEFAULT_SHOW);
  const s = parseShow(JSON.stringify({ compact: { size: true, labels: "no" }, preview: "x", table: { size: true } }));
  assert.equal(s.compact.size, true);
  assert.equal(s.compact.labels, DEFAULT_SHOW.compact.labels);
  assert.deepEqual(s.preview, DEFAULT_SHOW.preview);
  assert.ok(!("table" in s));
});

test("Sent and Drafts show who the mail went to: names, else addresses, then +N", () => {
  assert.equal(showsRecipients("\\Sent"), true);
  assert.equal(showsRecipients("\\Drafts"), true);
  for (const f of ["\\Inbox", "\\Archive", null, undefined]) assert.equal(showsRecipients(f), false, String(f));
  assert.equal(recipientsText({}), "");
  assert.equal(recipientsText({ sentTo: [] }), "");
  assert.equal(recipientsText({ sentTo: [{ name: "Anna Berg", address: "anna@x.se" }, { name: " ", address: "bo@x.se" }] }), "Anna Berg, bo@x.se");
  const four = ["a", "b", "c", "d"].map((n) => ({ name: n.toUpperCase(), address: `${n}@x.se` }));
  assert.equal(recipientsText({ sentTo: four }), "A, B, C +1");
  // more than the row carries: counted too
  assert.equal(recipientsText({ sentTo: four, sentToMore: 7 }), "A, B, C +8");
  assert.equal(recipientsText({ sentTo: four.slice(0, 2), sentToMore: 2 }), "A, B +2");
});
