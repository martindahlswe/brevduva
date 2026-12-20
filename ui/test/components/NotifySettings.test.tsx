// Settings > Notifications and privacy (ui/src/NotifySettings.tsx) in the desktop app: the new-mail switch is the mail
// service's setting, the rest (quiet hours, reminders, which accounts and folders notify) the app's own. When the service
// doesn't answer, only the switch says so; the app's own settings stay there and can still be changed.
import { test } from "node:test";
import assert from "node:assert/strict";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import type { AccountSummary } from "../../shared/src/index.ts";
import { absent, mockApi, show, writes, type Call } from "./helpers.tsx";

// the desktop app's bridge, before the screen's modules read it (embed.ts takes it once, when it loads)
(window as any).brevduvaDesktop = { native: { platform: "darwin" }, onNavigate: () => {} };
const { Notifications } = await import("../../src/NotifySettings.tsx");

const ACCOUNTS = [{ id: "acc1", name: "Work", email: "anna@example.com" }] as AccountSummary[];
const NOTIFY = {
  mutedAccounts: [], vipOnlyAccounts: [], folders: {}, eventReminders: true, replyDelay: 0,
  quiet: { on: false, from: "22:00", to: "07:00", days: [], allDay: [], vipsThrough: true },
};
// waits long enough for a busy machine running every test file at once (the default second is not always)
const SLOW = { timeout: 5000 };
const VIPS = { vips: [{ address: "boss@example.com", name: "Bo Boss" }], total: 0, unseen: 0 };

test("the mail service doesn't answer: the switch says so with Try again; quiet hours, reminders and VIPs stay usable", async () => {
  let prefs: "down" | "up" = "down";
  const calls = mockApi({
    "GET /prefs": () => (prefs === "down" ? { status: 503, error: "The mail service did not answer" } : { notifyNewMail: true }),
    "GET /desktop/notify": NOTIFY,
    "PATCH /desktop/notify": (c: Call) => ({ ...NOTIFY, ...c.body, quiet: { ...NOTIFY.quiet, ...c.body.quiet } }),
    "GET /vips": VIPS,
  });
  show(<Notifications accounts={ACCOUNTS} />);

  const alert = await screen.findByText(/Couldn't load whether new mail notifies: The mail service did not answer/, undefined, SLOW);
  assert.equal(alert.getAttribute("role"), "alert", "read out by a screen reader");
  absent(screen.queryByRole("checkbox", { name: /Show a notification for new mail/ }), "no switch with a made-up value");
  // the app's own settings are all there
  await screen.findByRole("heading", { name: "Quiet hours" }, SLOW);
  assert.ok(await screen.findByRole("checkbox", { name: /Remind me of calendar events/ }, SLOW));
  assert.ok(await screen.findByRole("checkbox", { name: /Work/ }, SLOW), "which accounts notify");
  await screen.findByRole("heading", { name: "VIPs" }, SLOW);

  // …and they save
  fireEvent.click(await screen.findByRole("checkbox", { name: /No banners or sounds for new mail/ }, SLOW));
  await waitFor(() => assert.deepEqual(writes(calls), [{ method: "PATCH", path: "/desktop/notify", body: { quiet: { on: true } } }]), SLOW);

  // the service is back: Try again shows the switch
  prefs = "up";
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  const sw = await screen.findByRole("checkbox", { name: /Show a notification for new mail/ }, SLOW) as HTMLInputElement;
  assert.equal(sw.checked, true);
  absent(screen.queryByText(/Couldn't load whether new mail notifies/));
});

test("everything answers: the switch shows the service's value", async () => {
  mockApi({ "GET /prefs": { notifyNewMail: false }, "GET /desktop/notify": NOTIFY, "GET /vips": VIPS });
  show(<Notifications accounts={ACCOUNTS} />);
  const sw = await screen.findByRole("checkbox", { name: /Show a notification for new mail/ }) as HTMLInputElement;
  await waitFor(() => assert.equal(sw.disabled, false));
  assert.equal(sw.checked, false);
  // switched off: which accounts notify isn't asked
  absent(screen.queryByRole("group", { name: "New mail from these accounts" }));
});

test("a VIP's Remove button says whom it removes", async () => {
  mockApi({ "GET /prefs": { notifyNewMail: true }, "GET /desktop/notify": NOTIFY, "GET /vips": VIPS });
  show(<Notifications accounts={ACCOUNTS} />);
  assert.ok(await screen.findByRole("button", { name: "Remove Bo Boss" }));
});
