import { getPref, onPrefChange, type ThemeId } from "./prefs.ts";
import { setNextcloudThemeOn } from "./theme.ts";
import { desktop } from "./embed.ts";
import "./themes.css";

/**
 * The colour themes offered under Settings > Appearance and keyboard (their colours are in themes.css). "Automatic" is how
 * Mail always looked: Nextcloud's theme inside Nextcloud, otherwise the system's light or dark mode. The choice is kept in
 * this browser (like the list density) so it applies before the first paint.
 */
export interface ThemeOption { id: ThemeId; label: string; dark: boolean; swatch: { header: string; nav: string; bg: string; accent: string } }

export const THEMES: ThemeOption[] = [
  { id: "auto", label: "Automatic", dark: false, swatch: { header: "#ffffff", nav: "#f6f7f8", bg: "#ffffff", accent: "#0b6bcb" } },
  { id: "light", label: "Light", dark: false, swatch: { header: "#ffffff", nav: "#f8f8f9", bg: "#ffffff", accent: "#0b6bcb" } },
  { id: "dark", label: "Dark", dark: true, swatch: { header: "#16181b", nav: "#1d1f23", bg: "#16181b", accent: "#5aa9f0" } },
  { id: "macos", label: "macOS", dark: false, swatch: { header: "#ebeaf0", nav: "#e3e2e8", bg: "#ffffff", accent: "#007aff" } },
  { id: "kde", label: "KDE", dark: false, swatch: { header: "#eff0f1", nav: "#eff0f1", bg: "#ffffff", accent: "#3daee9" } },
  { id: "gnome", label: "GNOME", dark: false, swatch: { header: "#ebebed", nav: "#ebebed", bg: "#ffffff", accent: "#3584e4" } },
  { id: "denim", label: "Denim", dark: false, swatch: { header: "#192a4d", nav: "#1e325c", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "sapphire", label: "Sapphire", dark: false, swatch: { header: "#1542a2", nav: "#174ab5", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "quartz", label: "Quartz", dark: false, swatch: { header: "#e8e9ed", nav: "#f4f4f6", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "indigo", label: "Indigo", dark: true, swatch: { header: "#11192a", nav: "#151e32", bg: "#111827", accent: "#7a9ff0" } },
  { id: "onyx", label: "Onyx", dark: true, swatch: { header: "#24272d", nav: "#202228", bg: "#191b1f", accent: "#3aa5ea" } },
];

const known = new Set(THEMES.map((t) => t.id));

/** Puts the chosen theme on the page now and whenever it changes (also from another tab). */
export function installTheme() {
  let current = "";
  const apply = () => {
    const raw = getPref("theme");
    const id: ThemeId = known.has(raw) ? raw : "auto";
    if (id === current) return;
    current = id;
    const root = document.documentElement;
    if (id === "auto") delete root.dataset.ncmailTheme; else root.dataset.ncmailTheme = id;
    setNextcloudThemeOn(id === "auto");
    // the desktop app: the native window goes with the theme of its system (macOS: inset title bar and translucent
    // sidebar; GNOME: the header as the title bar). KDE windows keep their title bar, which KWin draws.
    const platform = desktop?.native?.platform;
    desktop?.setNativeLook?.(id === (platform === "darwin" ? "macos" : platform === "linux" ? "gnome" : ""));
  };
  // the desktop app passes the system's accent colour (and its changes) and says whether the window is native
  const native = desktop?.native;
  if (native) {
    if (native.chrome) document.documentElement.classList.add("native-chrome");
    const accent = (c: string | null) => { if (c) document.documentElement.style.setProperty("--system-accent", c); };
    accent(native.accent);
    desktop?.onAccent?.(accent);
  }
  apply();
  onPrefChange(apply);
}
