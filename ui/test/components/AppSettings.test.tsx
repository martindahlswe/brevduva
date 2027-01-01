// Settings → App and updates (ui/src/AppSettings.tsx): what a computer has in the app's menus, for a phone, which has
// none. The page is there only on a phone and only in the desktop app, shows things as the app says they are, and asks
// the app to do what is picked.
import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { absent, mockApi, show } from "./helpers.tsx";

// the desktop app's bridge, before the screens' modules read it (embed.ts takes it once, when it loads)
const START = { version: "1.9.0", update: "Check for Updates…", canUpdate: true, auto: true, tray: false };
let state = { ...START }, picked: string[] = [], fails = false;
let tell: (s: typeof state) => void = () => {};
(window as any).brevduvaDesktop = {
  native: { platform: "linux" }, onNavigate: () => {},
  appState: async () => state, onAppState: (fn: typeof tell) => { tell = fn; },
  appChoice: async (id: string) => {
    if (fails) throw new Error("The app did not answer");
    picked.push(id);
    if (id === "auto" || id === "tray") { state = { ...state, [id]: !state[id] }; tell(state); }
  },
};
let width = 400;
window.matchMedia = ((q: string) => {
  const max = /max-width: (\d+)px/.exec(q), min = /min-width: (\d+)px/.exec(q);
  return { matches: (!!max || !!min) && (!max || width <= +max[1]!) && (!min || width >= +min[1]!), media: q, addEventListener() {}, removeEventListener() {} };
}) as unknown as typeof window.matchMedia;
afterEach(() => { state = { ...START }; picked = []; fails = false; width = 400; });

const { Settings } = await import("../../src/Settings.tsx");
type Page = import("../../src/Settings.tsx").SettingsPage;
function ShowSettings({ start = { kind: "reading" }, atList = true }: { start?: Page; atList?: boolean }) {
  const [page, setPage] = useState<Page>(start);
  return <Settings accounts={[]} page={page} onPage={setPage} startAtList={atList} onChanged={() => {}} onAdded={() => {}} onRemoved={() => {}} />;
}
const button = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;
const box = (name: string) => screen.getByRole("checkbox", { name }) as HTMLInputElement;

test("a phone's list of pages has App and updates, and it opens", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings />);
  fireEvent.click(button("App and updates"));
  assert.ok(await screen.findByText("You have version 1.9.0."));
  assert.equal(document.querySelector(".phone-head h1")!.textContent, "App and updates");
});

test("a computer has these in its menus: no such page in the list", () => {
  width = 1280;
  mockApi({ "/prefs": {} });
  show(<ShowSettings />);
  assert.ok(button("Keyboard"));
  absent(screen.queryByRole("button", { name: "App and updates" }));
});

test("each choice asks the app for its menu item", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "app" }} atList={false} />);
  await screen.findByText("You have version 1.9.0.");
  for (const name of ["Check for Updates…", "Make default", "Reload window", "Open logs folder", "Show data folder", "Brevduva on GitHub", "Quit"]) fireEvent.click(button(name));
  await waitFor(() => assert.deepEqual(picked, ["update", "default", "reload", "logs", "data", "github", "quit"]));
});

test("the switches show what the app has saved", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "app" }} atList={false} />);
  await screen.findByText("You have version 1.9.0.");
  assert.deepEqual([box("Check for updates automatically").checked, box("Show in the system tray").checked], [true, false]);
  fireEvent.click(box("Check for updates automatically"));
  fireEvent.click(box("Show in the system tray"));
  await waitFor(() => assert.deepEqual([box("Check for updates automatically").checked, box("Show in the system tray").checked], [false, true]));
});

test("the update button follows the app: checking, then the version to install", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "app" }} atList={false} />);
  await screen.findByText("You have version 1.9.0.");
  act(() => tell({ ...state, update: "Checking for Updates…", canUpdate: false }));
  assert.ok(button("Checking for Updates…").disabled);
  act(() => tell({ ...state, update: "Restart to Install Brevduva 1.10.0", canUpdate: true }));
  assert.ok(!button("Restart to Install Brevduva 1.10.0").disabled);
});

test("the open-source licences open from here, and Back and Escape close them", async () => {
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "app" }} atList={false} />);
  await screen.findByText("You have version 1.9.0.");
  const dialog = () => screen.queryByRole("dialog", { name: "Open-source licences" });
  fireEvent.click(button("Open-source licences"));
  fireEvent.click(within(dialog()!).getByRole("button", { name: "Back" }));
  absent(dialog());
  fireEvent.click(button("Open-source licences"));
  assert.ok(dialog());
  fireEvent.keyDown(window, { key: "Escape" });
  absent(dialog());
});

test("a choice that fails says so", async () => {
  fails = true;
  mockApi({ "/prefs": {} });
  show(<ShowSettings start={{ kind: "app" }} atList={false} />);
  await screen.findByText("You have version 1.9.0.");
  fireEvent.click(button("Show data folder"));
  assert.equal((await screen.findByText("The app did not answer")).getAttribute("role"), "alert");
});
