import { getPref, onPrefChange, type ThemeId } from "./prefs.ts";
import { setNextcloudThemeOn } from "./theme.ts";
import { desktop } from "./embed.ts";
import { N_ } from "./i18n.ts";
// the themes' CSS, one file each (themes/): the colour themes, what they share, then the desktop looks
import "./themes/colours.css";
import "./themes/shared.css";
import "./themes/macos.css";
import "./themes/kde.css";
import "./themes/gnome.css";

/**
 * The colour themes offered under Settings > Appearance and keyboard (their CSS is in themes/). "Automatic" is how
 * Mail always looked: Nextcloud's theme inside Nextcloud, otherwise the system's light or dark mode. The choice is kept in
 * this browser (like the list density) so it applies before the first paint.
 */
/**
 * `dark`: always dark. `followsSystem`: light or dark as the system is set (Automatic and the desktop looks), so a preview
 * should show both; `swatch` is then its light look.
 */
/** `label` is shown with t(label). */
export interface ThemeOption { id: ThemeId; label: string; dark: boolean; followsSystem?: true; swatch: { header: string; nav: string; bg: string; accent: string } }

export const THEMES: ThemeOption[] = [
  { id: "auto", label: N_("Automatic"), dark: false, followsSystem: true, swatch: { header: "#ffffff", nav: "#f6f7f8", bg: "#ffffff", accent: "#0b6bcb" } },
  { id: "light", label: N_("Light"), dark: false, swatch: { header: "#ffffff", nav: "#f8f8f9", bg: "#ffffff", accent: "#0b6bcb" } },
  { id: "dark", label: N_("Dark"), dark: true, swatch: { header: "#16181b", nav: "#1d1f23", bg: "#16181b", accent: "#5aa9f0" } },
  { id: "macos", label: "macOS", dark: false, followsSystem: true, swatch: { header: "#ebeaf0", nav: "#e3e2e8", bg: "#ffffff", accent: "#007aff" } },
  { id: "kde", label: "KDE", dark: false, followsSystem: true, swatch: { header: "#eff0f1", nav: "#eff0f1", bg: "#ffffff", accent: "#3daee9" } },
  { id: "gnome", label: "GNOME", dark: false, followsSystem: true, swatch: { header: "#ebebed", nav: "#ebebed", bg: "#ffffff", accent: "#3584e4" } },
  { id: "denim", label: N_("Denim"), dark: false, swatch: { header: "#192a4d", nav: "#1e325c", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "sapphire", label: N_("Sapphire"), dark: false, swatch: { header: "#1542a2", nav: "#174ab5", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "quartz", label: N_("Quartz"), dark: false, swatch: { header: "#e8e9ed", nav: "#f4f4f6", bg: "#ffffff", accent: "#1c58d9" } },
  { id: "indigo", label: N_("Indigo"), dark: true, swatch: { header: "#11192a", nav: "#151e32", bg: "#111827", accent: "#7a9ff0" } },
  { id: "onyx", label: N_("Onyx"), dark: true, swatch: { header: "#24272d", nav: "#202228", bg: "#191b1f", accent: "#3aa5ea" } },
];

const known = new Set(THEMES.map((t) => t.id));

/** Relative luminance (WCAG) of a colour the browser understands, or null if it can't be read. */
function luminance(color: string): number | null {
  const probe = document.createElement("span");
  probe.style.color = color;
  if (!probe.style.color) return null;
  document.documentElement.appendChild(probe);
  const rgb = getComputedStyle(probe).color.match(/[\d.]+/g)?.slice(0, 3).map(Number);
  probe.remove();
  if (!rgb || rgb.length < 3) return null;
  const [r, g, b] = rgb.map((v) => { const c = v / 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });
  return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
}
/**
 * Text on the system's accent colour: white or near-black, whichever stands out more against it (a yellow, orange or
 * light green accent gets dark text, a blue or purple one white). Null if the colour can't be read.
 */
export function textOn(accent: string): string | null {
  const l = luminance(accent);
  if (l == null) return null;
  const white = 1.05 / (l + 0.05), dark = (l + 0.05) / (0.0137 + 0.05); // #1d1d1f
  return white >= dark ? "#ffffff" : "#1d1d1f";
}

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
    document.documentElement.dataset.platform = native.platform; // the window buttons are on the left only on a Mac
    // and the text that goes on it (themes/macos.css and the others: --system-accent-text), worked out from its lightness
    const accent = (c: string | null) => {
      if (!c) return;
      const style = document.documentElement.style;
      style.setProperty("--system-accent", c);
      const text = textOn(c);
      if (text) style.setProperty("--system-accent-text", text); else style.removeProperty("--system-accent-text");
    };
    accent(native.accent);
    desktop?.onAccent?.(accent);
  }
  apply();
  onPrefChange(apply);
}
