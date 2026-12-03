// The Linux desktop's accent colour, for the KDE and GNOME themes. Electron only reads it on macOS and Windows, so it is
// read here from where each desktop keeps it: GNOME (46 and later) in GSettings, KDE Plasma in kdeglobals.
import { execFileSync, spawn } from "node:child_process";
import { readFileSync, watch } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

export type LinuxDesktop = "gnome" | "kde" | "other";

export function linuxDesktop(): LinuxDesktop {
  const d = `${process.env.XDG_CURRENT_DESKTOP ?? ""}:${process.env.DESKTOP_SESSION ?? ""}`.toLowerCase();
  if (d.includes("kde") || d.includes("plasma")) return "kde";
  if (d.includes("gnome") || d.includes("unity") || d.includes("ubuntu")) return "gnome";
  return "other";
}

// libadwaita's accent colours (GNOME 47), by their names in GSettings
const GNOME_ACCENTS: Record<string, string> = {
  blue: "#3584e4", teal: "#2190a4", green: "#3a944a", yellow: "#c88800", orange: "#ed5b00",
  red: "#e62d42", pink: "#d56199", purple: "#9141ac", slate: "#6f8396",
};

export function gnomeAccent(raw?: string): string | null {
  try {
    const v = raw ?? execFileSync("gsettings", ["get", "org.gnome.desktop.interface", "accent-color"], { encoding: "utf8", timeout: 1500 });
    return GNOME_ACCENTS[v.replace(/['"\s]/g, "").replace(/^.*accent-color:/, "")] ?? null;
  } catch { return null; }
}

const kdeglobals = () => join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "kdeglobals");

/** "r,g,b" or "#rrggbb" as #rrggbb. */
function kdeColor(v: string | undefined): string | null {
  if (!v) return null;
  const s = v.trim();
  if (/^#[0-9a-f]{6}$/i.test(s)) return s.toLowerCase();
  const m = /^(\d{1,3}),\s*(\d{1,3}),\s*(\d{1,3})/.exec(s);
  return m ? `#${m.slice(1, 4).map((n) => Math.min(255, +n).toString(16).padStart(2, "0")).join("")}` : null;
}

/** Plasma's accent colour: [General] AccentColor when set (Plasma 5.25+), otherwise the colour scheme's selection colour. */
export function kdeAccent(text?: string): string | null {
  let ini: string;
  try { ini = text ?? readFileSync(kdeglobals(), "utf8"); } catch { return null; }
  const sections = new Map<string, Map<string, string>>();
  let cur: Map<string, string> | undefined;
  for (const line of ini.split(/\r?\n/)) {
    const sec = /^\s*\[([^\]]+)\]\s*$/.exec(line);
    if (sec) { cur = new Map(); sections.set(sec[1]!, cur); continue; }
    const kv = /^\s*([^=#;]+?)\s*=\s*(.*)$/.exec(line);
    if (kv && cur) cur.set(kv[1]!, kv[2]!);
  }
  return kdeColor(sections.get("General")?.get("AccentColor")) ?? kdeColor(sections.get("Colors:Selection")?.get("BackgroundNormal"));
}

/** The accent colour of the desktop the app runs in, or null. */
export function linuxAccent(): string | null {
  const d = linuxDesktop();
  return d === "kde" ? kdeAccent() : d === "gnome" ? gnomeAccent() : (kdeAccent() ?? gnomeAccent());
}

/** Calls back when the desktop's accent colour changes. */
export function watchLinuxAccent(changed: () => void) {
  const d = linuxDesktop();
  if (d === "gnome") {
    try {
      const mon = spawn("gsettings", ["monitor", "org.gnome.desktop.interface", "accent-color"], { stdio: ["ignore", "pipe", "ignore"] });
      mon.on("error", () => {});
      mon.stdout.on("data", () => changed());
      mon.unref();
      process.on("exit", () => mon.kill());
    } catch { /* no gsettings */ }
  } else if (d === "kde") {
    // Plasma rewrites kdeglobals by renaming a new file over it, so the folder is watched
    let timer: NodeJS.Timeout | undefined;
    try {
      const dir = join(kdeglobals(), "..");
      watch(dir, (_e, name) => {
        if (name !== "kdeglobals") return;
        clearTimeout(timer);
        timer = setTimeout(changed, 300);
      }).unref();
    } catch { /* no config folder */ }
  }
}
