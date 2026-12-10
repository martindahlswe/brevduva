export interface ThemeInfo { enabled: boolean; name?: string; slogan?: string; color?: string | null; cssUrl?: string; logoUrl?: string }

const KEY = "ncmail.theme";
const saved = (): ThemeInfo | null => { try { return JSON.parse(localStorage.getItem(KEY) ?? "null"); } catch { return null; } };
export let theme: ThemeInfo = saved() ?? { enabled: false };

let linkEl: HTMLLinkElement | null = null;
const DARK = "ncmail.dark";
const cssHref = (url: string) => (localStorage.getItem(DARK) === "1" ? `${url}${url.includes("?") ? "&" : "?"}variant=dark` : url);
/** Nextcloud says whether the user uses its dark theme: load that variant of the theme sheet. */
export function setDark(dark: boolean) {
  if ((localStorage.getItem(DARK) === "1") === dark) return;
  localStorage.setItem(DARK, dark ? "1" : "0");
  if (linkEl && theme.cssUrl) linkEl.href = cssHref(theme.cssUrl);
  colorScheme();
}

/**
 * The browser's own parts (open dropdown lists, date pickers, scrollbars) light or dark as Nextcloud's theme is, while it
 * applies; otherwise the page's own rule (light or dark as the system is, or the chosen theme's) holds.
 */
function colorScheme() {
  const style = document.documentElement.style;
  if (linkEl && ncThemeOn) style.colorScheme = localStorage.getItem(DARK) === "1" ? "dark" : "light";
  else style.removeProperty("color-scheme");
}

function attach(info: ThemeInfo) {
  const link = document.createElement("link");
  linkEl = link;
  link.rel = "stylesheet";
  link.href = cssHref(info.cssUrl!);
  link.disabled = !ncThemeOn;
  document.head.appendChild(link);
  colorScheme();
}

let ncThemeOn = true;
/** A theme chosen in Settings takes the place of Nextcloud's: its stylesheet is switched off (and back on for "Automatic"). */
export function setNextcloudThemeOn(on: boolean) {
  ncThemeOn = on;
  if (linkEl) linkEl.disabled = !on;
  colorScheme();
}

/**
 * Appends the instance's theme stylesheet AFTER our bundled CSS. Our styles only use Nextcloud's own
 * variable names (--color-primary-element, --color-main-background, ...) with built-in fallbacks,
 * so whatever theme the instance serves (default, admin-branded, dark, external theme) takes over.
 *
 * Nothing waits for it: the page renders at once with the fallbacks. On repeat visits the stylesheet address is remembered,
 * so it is attached straight away (from the browser cache) and applies before or with the first paint; the theme info is refreshed
 * in the background. Only the very first visit attaches it when /api/theme answers, which is while Nextcloud is still vouching for
 * the user (a skeleton is all there is to see then), so the real screen appears themed.
 */
export function loadNextcloudTheme() {
  const known = saved();
  if (known?.enabled && known.cssUrl) attach(known);
  fetch("/api/theme").then((r) => r.json()).then((info: ThemeInfo) => {
    theme = info;
    localStorage.setItem(KEY, JSON.stringify(info));
    if (info.enabled && info.cssUrl && !linkEl) attach(info);
  }).catch(() => { /* fall back to built-in defaults */ });
}
