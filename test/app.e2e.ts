// Starts the built app (pnpm build first) in a data folder of its own, against a stand-in for GitHub's API, and checks
// that it comes up (database, service, window with the web app) and finds the newer release. Run: pnpm test:app
import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { _electron as electron } from "playwright-core";

test("the app starts, shows the mail app and finds a newer release", { timeout: 180_000 }, async () => {
  const asked: string[] = [];
  const github = createServer((req, res) => {
    asked.push(req.url ?? "");
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ tag_name: "v99.0.0", html_url: "https://example.invalid/release", assets: [] }));
  });
  await new Promise<void>((r) => github.listen(0, "127.0.0.1", r));
  const root = mkdtempSync(join(tmpdir(), "brevduva-app-"));
  const app = await electron.launch({
    args: [...(process.platform === "linux" ? ["--no-sandbox"] : []), "."], // CI runners do not allow Chromium's sandbox
    env: { ...process.env, BREVDUVA_DATA_ROOT: root, BREVDUVA_UPDATE_API: `http://127.0.0.1:${(github.address() as { port: number }).port}`, BREVDUVA_UPDATE_DELAY: "1500" },
  });
  try {
    const win = await app.firstWindow();
    await win.waitForURL(/^http:\/\/127\.0\.0\.1:\d+\//, { timeout: 120_000 });
    // the web app talks to the service (with the window's token): the first-run screen asks for an account
    await win.locator("body").filter({ hasText: /account|IMAP|Add/i }).waitFor({ timeout: 60_000 });

    const deadline = Date.now() + 20_000;
    let labels: string[] = [];
    while (Date.now() < deadline) {
      labels = await app.evaluate(({ Menu }) => {
        const out: string[] = [];
        const walk = (m: Electron.Menu | null | undefined) => m?.items.forEach((i) => { out.push(i.label); walk(i.submenu); });
        walk(Menu.getApplicationMenu());
        return out;
      });
      if (labels.some((l) => l.includes("99.0.0"))) break;
      await new Promise((r) => setTimeout(r, 250));
    }
    assert.deepEqual(asked, ["/repos/martindahlswe/brevduva/releases/latest"]);
    // a development build cannot install it, so it offers the release page
    assert.ok(labels.includes("Download Brevduva 99.0.0…"), labels.join(" | "));
    assert.ok(labels.includes("Check for Updates Automatically"));
  } finally {
    await app.close();
    github.close();
    const logs = readFileSync(join(root, "Brevduva (development)", "logs", "desktop.log"), "utf8");
    assert.match(logs, /update check: latest is 99\.0\.0/);
    rmSync(root, { recursive: true, force: true });
  }
});
