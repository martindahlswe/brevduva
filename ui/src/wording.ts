/**
 * Shortcut hints in tooltips and menus are written as in the keyboard help: keys separated by a space, Shift spelled out,
 * ⌘ on Apple devices and Ctrl elsewhere ("⌘ Enter", "Ctrl S", "Shift I").
 */
export const MOD = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform) ? "⌘" : "Ctrl";
export const withMod = (key: string) => `${MOD} ${key}`;

/** Where something is set, with the names the Settings menu uses: "Settings › Work › Labels and saved searches". */
export const settingsPath = (...pages: (string | undefined)[]) => ["Settings", ...pages.filter(Boolean)].join(" › ");
/** The text of the Labels menu when an account has no labels yet. */
export const noLabelsYet = (account?: { name: string }) => `No labels yet: add them in ${settingsPath(account?.name, "Labels and saved searches")}`;
