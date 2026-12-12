/**
 * How far a recipient's OpenPGP key can be trusted, as the composer shows it (encryptionHints.tsx, Compose.tsx): a key
 * you imported or made, or one their provider publishes, is verified; one that only came with their mail (Autocrypt)
 * is unverified. It is used when you choose to encrypt, but never suggested nor switched on by itself.
 */
import { N_ } from "./i18n.ts";

export interface KeyReach {
  email: string;
  pgp: boolean;
  smime: boolean;
  /** where their OpenPGP key came from: "wkd" (their provider), "autocrypt" (their mail), else imported or made here */
  pgpFrom?: string | null;
  /** only an old key from their mail */
  pgpStale?: boolean;
  /** only a key that came with their mail: nobody vouches for it */
  pgpUnverified?: boolean;
  /** their provider is being asked for a key right now */
  looking?: boolean;
}

export type Lock = "verified" | "unverified" | "none" | "looking";

/** The lock on their chip. An S/MIME certificate counts as verified (a certificate authority vouches for it). */
export function lockOf(r: Pick<KeyReach, "pgp" | "smime" | "pgpUnverified" | "looking">): Lock {
  if (r.smime || (r.pgp && !r.pgpUnverified)) return "verified";
  if (r.pgp) return "unverified";
  return r.looking ? "looking" : "none";
}

/** The chip's words (untranslated, with {address}): why the lock looks as it does. */
export function lockText(r: Pick<KeyReach, "pgp" | "smime" | "pgpFrom" | "pgpStale" | "pgpUnverified" | "looking">): string[] {
  switch (lockOf(r)) {
    case "verified":
      return [r.pgp && r.pgpFrom === "wkd" ? N_("{address} can get encrypted mail (key found at their mail provider)") : N_("{address} can get encrypted mail")];
    case "unverified":
      return [N_("Unverified key for {address}: it came with their mail, so encrypting isn't suggested. You can still encrypt by hand."),
        ...(r.pgpStale ? [N_("Their recent mail came without their key, so it may be out of date.")] : [])];
    case "looking":
      return [N_("Looking for a key for {address}…")];
    default:
      return [N_("No key for {address}: they can't get encrypted mail yet")];
  }
}

/** The recipients whose only OpenPGP key is unverified (for the note while encrypting with OpenPGP). */
export function unverifiedOf(recipients: KeyReach[]): string[] {
  return recipients.filter((r) => r.pgp && r.pgpUnverified).map((r) => r.email);
}
