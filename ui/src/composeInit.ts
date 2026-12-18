/** What the composer starts with (a plain .ts file, so code without JSX, such as replies.ts and its tests, can use the type). */
import type { UploadedFile } from "./api.ts";
/** A follow-up reminder choice (followUps.ts FollowUpChoice; written out here because followUps.ts pulls in JSX). */
type FollowUpChoice = string;

export interface SecurityChoice { sign: boolean; encrypt: boolean; protocol: "pgp" | "smime" }

export interface ComposeInit {
  accountId?: string; identityId?: string; to?: string; cc?: string; bcc?: string; subject?: string; body?: string;
  /** A line about who it is addressed to, shown while writing ("2 members have no email address and were left out"). */
  note?: string;
  /** Initial rich-text body (takes precedence over `body`). */
  html?: string;
  /** Written as plain text (the text is `body`): carried over from another composer. When not given: a reopened draft
   * without an HTML part is plain text, a reply follows the original's format (if so set), anything else the setting. */
  plain?: boolean;
  /** The message replied to has no HTML part (replies.ts). */
  originalPlain?: boolean;
  inReplyTo?: string; references?: string[]; attachments?: UploadedFile[];
  /** The message answered (its id here), for writing help's "Draft a reply". */
  replyToId?: string;
  /** UID of an existing draft in the Drafts folder being edited. */
  draftUid?: number;
  /** Start with signing / encryption switched on (for example when replying to an encrypted message). */
  security?: SecurityChoice;
  /** Files in the user's Nextcloud to attach right away ("Send by mail" in Files). */
  ncFiles?: string[];
  /** Ask for a read receipt (when not given: the setting under Settings > Writing). */
  readReceipt?: boolean;
  /** Remind me if no reply (followUps.ts): when, counted from sending. */
  followUp?: FollowUpChoice;
  /** The body already ends with the sender's signature (carried over from another composer): none is added. */
  signatureIn?: boolean;
  /** Text written already, above the signature and the quote (a reply typed into a notification that could not be sent). */
  lead?: string;
  /** Carried over from the composer in the app to a window of its own (popout.ts): whether the saved draft is one the
   * person chose to keep (else closing with "Discard" deletes it, as before), and whether closing should ask. */
  carried?: { kept: boolean; edited: boolean };
}
