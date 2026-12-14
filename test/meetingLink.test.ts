import { test } from "node:test";
import assert from "node:assert/strict";
import { meetingIn, notesWithout, placeWithout } from "../ui/src/meetingLink.ts";

/** Teams and Meet links and dial-in numbers in event text: found as before, and found quickly whatever the text. */

const ms = (f: () => unknown) => { const t = performance.now(); f(); return performance.now() - t; };

test("meeting links and dial-in numbers are read as before", () => {
  const teams = meetingIn("Microsoft Teams Meeting", "________________\nMicrosoft Teams meeting\nJoin on your computer\nClick here to join the meeting <https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%22Tid%22%3a%22x%22%7d>.\n"
    + "Meeting ID: 123 456 789 012\nPasscode: aB3cD4\n+46 8 505 248 01,,123456789#   Sweden, Stockholm\nPhone Conference ID: 123 456 789#\n________________\nMy own notes");
  assert.equal(teams?.url, "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%22Tid%22%3a%22x%22%7d");
  assert.equal(teams?.meetingId, "123 456 789 012");
  assert.equal(teams?.passcode, "aB3cD4");
  assert.deepEqual(teams?.dialIn, { number: "+46 8 505 248 01", label: "Conference ID", code: "123 456 789#" });
  // a link ends before what ends a sentence, and at a bracket
  assert.equal(meetingIn("Join: https://teams.microsoft.com/meet/123?p=x.", "")?.url, "https://teams.microsoft.com/meet/123?p=x");
  assert.equal(meetingIn("(https://teams.live.com/meet/9876)!", "")?.url, "https://teams.live.com/meet/9876");
  assert.equal(meetingIn("https://teams.microsoft.com/meet/a..)x", "")?.url, "https://teams.microsoft.com/meet/a");
  assert.equal(meetingIn("https://teams.microsoft.com/meet/a.b c", "")?.url, "https://teams.microsoft.com/meet/a.b");
  const meet = meetingIn("", "-::~:~::~:~::-\nJoin with Google Meet: https://meet.google.com/abc-defg-hij\nOr dial: (SE) +46 8-123 456 78 PIN: 123 456 789#\n-::~:~::~:~::-");
  assert.equal(meet?.url, "https://meet.google.com/abc-defg-hij");
  assert.deepEqual(meet?.dialIn, { number: "+46 8-123 456 78", label: "PIN", code: "123 456 789#" });
  assert.equal(notesWithout("Hello\n\n-::~:~::~:~::-\nJoin with Google Meet: https://meet.google.com/abc-defg-hij\n-::~:~::~:~::-", meet), "Hello");
  assert.equal(placeWithout("Room 1; Microsoft Teams Meeting; https://teams.microsoft.com/meet/123", meetingIn("https://teams.microsoft.com/meet/123", "")), "Room 1");
});

test("crafted event text is read in milliseconds", () => {
  const n = 100_000;
  const texts = [
    "https://teams.microsoft.com/meet/" + ".".repeat(n) + "x",
    "https://teams.microsoft.com/meet/a" + ".".repeat(n) + "\u0001",
    "Or dial: +1" + " ".repeat(n) + "x",
    "Or dial: +1 2" + " 3".repeat(n / 2) + "x",
    "+12345" + " ".repeat(n) + "x",
    "Meeting ID: 123456" + " ".repeat(n) + "x",
    "Conference ID: 1" + " ".repeat(n) + "x",
  ];
  for (const t of texts) {
    for (const [loc, desc] of [[t, "https://teams.microsoft.com/meet/1"], ["https://teams.microsoft.com/meet/1", t], ["https://meet.google.com/abc-defg-hij", t]] as const) {
      const took = ms(() => { const m = meetingIn(loc, desc); notesWithout(desc, m); placeWithout(loc, m); });
      assert.ok(took < 200, `${took.toFixed(0)} ms for ${JSON.stringify(t.slice(0, 40))}…`);
    }
  }
});
