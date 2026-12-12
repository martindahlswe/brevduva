import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api } from "./api.ts";
import { Icon } from "./icons.tsx";
import "./encryption.css";
import { N_, t } from "./i18n.ts";

/** One recipient as the composer's security check sees them. */
export interface RecipientCaps {
  email: string; pgp: boolean; smime: boolean;
  /** where their OpenPGP key came from: "wkd" (their provider), "autocrypt" (their mail), else imported or made here */
  pgpFrom?: string | null;
  /** only an old key from their mail: usable, but not a reason to suggest encrypting */
  pgpStale?: boolean;
  /** their provider is being asked for a key right now */
  looking?: boolean;
}
/** What this message could use: signing and encrypted drafts for the sender, which recipients have a key, and what to suggest. */
export interface Caps {
  from: string; sign: Record<"pgp" | "smime", boolean>; drafts?: Record<"pgp" | "smime", boolean>; recipients: RecipientCaps[];
  /** everyone can get encrypted mail of this kind */
  suggest?: "pgp" | "smime" | null;
  /** the account encrypts by itself when everyone can */
  autoEncrypt?: boolean;
  looking?: boolean;
}

// ---- the recipient chips' locks: what the last check said about each address, shared with every address field

interface Hint { has: boolean; from?: string | null; looking: boolean; stale: boolean }
let hints = new Map<string, Hint>();
/** Locks are shown once encryption is in play for this message: you have a key, someone you write to has one, or it is switched on. */
let relevant = false;
const listeners = new Set<() => void>();
const publish = (c: Caps | null, wanted: boolean) => {
  const next = new Map<string, Hint>();
  for (const r of c?.recipients ?? []) next.set(r.email.toLowerCase(), { has: r.pgp || r.smime, from: r.pgpFrom, looking: !!r.looking, stale: !!r.pgpStale });
  hints = next;
  relevant = !!c && (wanted || !!c.sign.pgp || !!c.sign.smime || (c.recipients ?? []).some((r) => r.pgp || r.smime));
  listeners.forEach((l) => l());
};
const subscribe = (cb: () => void) => { listeners.add(cb); return () => { listeners.delete(cb); }; };

const FROM: Record<string, string> = { wkd: N_("{address} can get encrypted mail (key found at their mail provider)"), autocrypt: N_("{address} can get encrypted mail (key sent along with their mail)") };

/** The lock on a recipient chip: closed when they can get encrypted mail, open when not, nothing while encryption isn't in play. */
export function ChipLock({ address }: { address: string }) {
  const h = useSyncExternalStore(subscribe, () => hints.get(address.toLowerCase()));
  const show = useSyncExternalStore(subscribe, () => relevant);
  if (!h || !show) return null;
  const title = h.has
    ? t(h.from && FROM[h.from] ? FROM[h.from]! : "{address} can get encrypted mail", { address }) + (h.stale ? ". " + t("Their recent mail came without their key, so it may be out of date.") : "")
    : h.looking ? t("Looking for a key for {address}…", { address }) : t("No key for {address}: they can't get encrypted mail yet", { address });
  return (
    <span className={`chip-lock${h.has ? " has" : ""}${h.looking ? " looking" : ""}`} title={title} aria-label={title} role="img">
      <Icon name={h.has ? "lock" : "unlock"} size={12} />
    </span>
  );
}

/**
 * The composer's security check: asked again a moment after the sender or recipients change, and a few more times while a
 * recipient's provider is being asked for a key (that never holds up typing: the answer comes on the next check).
 */
export function useSecurityCaps(accountId: string | undefined, identityId: string, allTo: string, wanted: boolean): Caps | null {
  const [caps, setCaps] = useState<Caps | null>(null);
  const [round, setRound] = useState(0);
  const tries = useRef(0);
  useEffect(() => { tries.current = 0; }, [accountId, identityId, allTo]);
  useEffect(() => {
    if (!accountId) return;
    let live = true;
    const timer = setTimeout(() => api<Caps>(`/accounts/${accountId}/security?identityId=${identityId}&to=${encodeURIComponent(allTo)}`)
      .then((c) => { if (live) setCaps(c); })
      .catch(() => {}), round ? 1500 : 250);
    return () => { live = false; clearTimeout(timer); };
  }, [accountId, identityId, allTo, round]);
  // ask again while lookups run, at most 8 times for one set of recipients
  useEffect(() => { if (caps?.looking && tries.current < 8) { tries.current++; setRound((n) => n + 1); } }, [caps]);
  useEffect(() => { publish(caps, wanted); }, [caps, wanted]);
  useEffect(() => () => publish(null, false), []);
  return caps;
}

/**
 * "Everyone can get encrypted mail — Encrypt": shown when everyone you write to has a key and the message isn't encrypted.
 * With "Encrypt automatically" on, encryption is switched on by itself, once per message (switching it off again sticks).
 */
export function EncryptSuggestion({ caps, encrypting, onEncrypt }: { caps: Caps | null; encrypting: boolean; onEncrypt: (protocol: "pgp" | "smime") => void }) {
  const auto = useRef(false);
  const suggest = caps?.suggest ?? null;
  useEffect(() => {
    if (suggest && caps?.autoEncrypt && !encrypting && !auto.current) { auto.current = true; onEncrypt(suggest); }
  }, [suggest, caps?.autoEncrypt, encrypting, onEncrypt]);
  if (!suggest || encrypting) return null;
  return (
    <div className="encrypt-suggest" role="status">
      <Icon name="lock" size={14} />
      <span>{caps!.recipients.length === 1 ? t("{address} can get encrypted mail", { address: caps!.recipients[0]!.email }) : t("Everyone can get encrypted mail")}</span>
      <button type="button" className="btn sm" onClick={() => onEncrypt(suggest)}>{t("Encrypt")}</button>
    </div>
  );
}
