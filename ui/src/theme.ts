/**
 * Mail once followed the Nextcloud instance's own theme and kept it under these keys. Brevduva never had that theme to
 * load, so what an older version left there is dropped at start-up; nothing reads it, and the colour theme chosen in
 * Settings (its own key, themes.ts) is left alone.
 */
const OLD_KEYS = ["ncmail.theme", "ncmail.dark"];

export function forgetNextcloudTheme(storage: Pick<Storage, "removeItem">) {
  for (const key of OLD_KEYS) {
    try { storage.removeItem(key); } catch { /* storage unavailable: nothing to forget */ }
  }
}
