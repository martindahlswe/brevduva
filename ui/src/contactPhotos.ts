import { useSyncExternalStore } from "react";
import { api } from "./api.ts";

/**
 * Contact photos for the mail list, the reader and recipient suggestions: which email addresses have a photo in the
 * address books, and where it is. Asked for once, again when contacts change here, and every ten minutes; the photos
 * themselves are cached by the browser (their address has the photo's fingerprint in it).
 */

type Photos = Record<string, { id: string; v: string }>;
let photos: Photos = {};
let loaded = 0;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();
const AGAIN_MS = 10 * 60_000;

export const contactPhotoUrl = (id: string, v: string) => `/api/addressbook/photo?id=${encodeURIComponent(id)}&v=${encodeURIComponent(v)}`;

/** Ask again (contacts were changed, imported or merged). */
export function refreshContactPhotos() {
  loading = api<Photos>("/addressbook/photos")
    .then((p) => { photos = p ?? {}; })
    .catch(() => {})
    .finally(() => { loaded = Date.now(); loading = null; listeners.forEach((l) => l()); });
  return loading;
}

function subscribe(l: () => void) {
  listeners.add(l);
  if (!loading && Date.now() - loaded > AGAIN_MS) void refreshContactPhotos();
  return () => { listeners.delete(l); };
}

/** The photo's address for this email address, or null. */
export function useContactPhoto(address: string | undefined): string | null {
  const key = (address ?? "").trim().toLowerCase();
  return useSyncExternalStore(subscribe, () => {
    const p = key ? photos[key] : undefined;
    return p ? contactPhotoUrl(p.id, p.v) : null;
  });
}
