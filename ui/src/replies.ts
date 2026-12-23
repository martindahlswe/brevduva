import type { AccountSummary } from "@brevduva/shared";
import { escapeHtml, messageAttachment, textToHtml, type MessageFull, type MessageItem } from "./api.ts";
import type { ComposeInit } from "./composeInit.ts";
import { fmtDateTime } from "./format.ts";
import { t, tn } from "./i18n.ts";

/** Someone else's HTML with its signature marks renamed: the composer takes a block marked data-signature as your own
 * signature (shown with its pictures loaded, and swapped or removed with the sender), so a message quoted or forwarded
 * must never carry one in. The attribute is found as an HTML parser finds an attribute name: after a space, a slash or
 * a quote, ending at a space, slash, = or >, in any case. */
export const withoutSignatureMarks = (html: string) => html.replace(/([\s/"'])data-signature(?=[\s/=>]|$)/gi, "$1data-quoted-signature");

/** What the composer starts with when replying to or forwarding a message (used by the reader and the list's right-click menu). */
const original = (m: MessageFull) => (m.html != null ? withoutSignatureMarks(m.html) : textToHtml(m.text));

/** Where a message is, for picking the address to answer from: a folder of a shared mailbox has one of its own. */
export type FolderPlace = { path: string; delimiter: string | null; namespace?: string };

/**
 * The sender address added for the shared mailbox a folder is in: the one whose sent mail is kept in that mailbox
 * (its Sent folder's parent holds the folder). Only someone else's (or public) folders: your own have none.
 */
export function identityOfFolder<I extends { sentFolder?: string }>(identities: I[], folder?: FolderPlace): I | undefined {
  const d = folder?.delimiter;
  if (!folder || !d || !folder.namespace || folder.namespace === "personal") return undefined;
  return identities.find((i) => {
    const cut = i.sentFolder ? i.sentFolder.lastIndexOf(d) : -1;
    if (cut <= 0) return false;
    const root = i.sentFolder!.slice(0, cut);
    return folder.path === root || folder.path.startsWith(root + d);
  });
}

/**
 * Which of your addresses to answer from: the one that sent it (your own sent mail), else the one it was sent to,
 * else the one the server delivered it to (Bcc, forwards), else the one of the shared mailbox it is in, else the
 * account's default.
 */
export function senderFor(m: MessageFull, accounts: AccountSummary[], accountId: string, folder?: FolderPlace) {
  const identities = accounts.find((a) => a.id === accountId)?.identities ?? [];
  const find = (addrs: string[]) => {
    const set = new Set(addrs.map((a) => a.toLowerCase()));
    return identities.find((i) => set.has(i.email.toLowerCase()));
  };
  const own = find([m.fromAddr]);
  const identity = own ?? find([...m.to, ...m.cc].map((a) => a.address)) ?? find(m.deliveredTo ?? []) ?? identityOfFolder(identities, folder) ?? identities.find((i) => i.isDefault) ?? identities[0];
  return { identity, sentByMe: !!own };
}

/** What an answer to, or a forward of, these messages starts with: when one of them came encrypted, so does the new
 *  message (from its first saved draft on), until you choose otherwise. */
const securityOf = (...list: MessageFull[]): ComposeInit["security"] => {
  const enc = list.map((m) => m.security?.encryption).find((e) => e?.status === "decrypted");
  return enc ? { sign: false, encrypt: true, protocol: enc.protocol } : undefined;
};

export function replyInit(m: MessageFull, accounts: AccountSummary[], accountId: string, all: boolean, folder?: FolderPlace): ComposeInit {
  const myEmails = accounts.flatMap((a) => a.identities.map((i) => i.email.toLowerCase()));
  const { identity, sentByMe } = senderFor(m, accounts, accountId, folder);
  const notMine = (a: string) => !!a && !myEmails.includes(a.toLowerCase());
  // replying to your own sent mail continues the conversation with its recipients, not with yourself
  const sentTo = sentByMe ? m.to.map((a) => a.address).filter(notMine) : [];
  const targets = sentTo.length ? sentTo : [m.replyTo[0] && !sentByMe ? m.replyTo[0].address : m.fromAddr];
  const others = !all ? [] : (sentByMe ? m.cc : [...m.to, ...m.cc]).map((a) => a.address).filter((a) => notMine(a) && !targets.includes(a));
  return {
    accountId, identityId: identity?.id, to: targets.join(", "), cc: [...new Set(others)].join(", "),
    subject: /^re:/i.test(m.subject) ? m.subject : `Re: ${m.subject}`,
    html: `<p></p><p>${escapeHtml(t("On {date}, {name} wrote:", { date: fmtDateTime(new Date(m.date)), name: m.fromName || m.fromAddr }))}</p><blockquote>${original(m)}</blockquote>`,
    inReplyTo: m.messageId ?? undefined, references: [...m.references, ...(m.messageId ? [m.messageId] : [])],
    replyToId: String(m.id),
    originalPlain: !m.html,
    security: securityOf(m),
  };
}

export const forwardInit = (m: MessageFull, accounts: AccountSummary[], accountId: string, folder?: FolderPlace): ComposeInit => ({
  accountId, identityId: senderFor(m, accounts, accountId, folder).identity?.id,
  subject: /^fwd?:/i.test(m.subject) ? m.subject : `Fwd: ${m.subject}`,
  html: `<p></p><p>${escapeHtml(t("---------- Forwarded message ----------"))}<br>${escapeHtml(t("From: {sender}", { sender: `${m.fromName} <${m.fromAddr}>` }))}<br>${escapeHtml(t("Date: {date}", { date: fmtDateTime(new Date(m.date)) }))}<br>${escapeHtml(t("Subject: {subject}", { subject: m.subject }))}</p>${original(m)}`,
  security: securityOf(m),
});

/** Reply to the mailing list a message came through (its List-Post address), with the usual subject and quote. */
export function replyToListInit(m: MessageFull, accounts: AccountSummary[], accountId: string, folder?: FolderPlace): ComposeInit {
  return { ...replyInit(m, accounts, accountId, false, folder), to: m.listPost ?? "", cc: "" };
}

/** Reads messages to forward, a few at a time: whether one of them came encrypted is known only then. One that can't be
 *  read is left out. */
export async function readAll(list: { id: string }[], read: (id: string) => Promise<MessageFull>): Promise<MessageFull[]> {
  const got: MessageFull[] = [], left = [...list];
  const worker = async () => { for (let r = left.shift(); r; r = left.shift()) await read(r.id).then((m) => { got.push(m); }, () => {}); };
  await Promise.all([worker(), worker(), worker(), worker()]);
  return got;
}

/** Forward messages as attachments (each as a .eml file), with nothing quoted; `first` (when loaded) picks the sender
 *  address; `loaded`: those of the messages that could be read here, whose encryption the new message keeps. */
export function forwardAsAttachmentInit(list: MessageItem[], accounts: AccountSummary[], accountId: string, first?: MessageFull, folder?: FolderPlace, loaded: MessageFull[] = first ? [first] : []): ComposeInit {
  const one = list.length === 1 ? list[0]! : null;
  return {
    accountId, identityId: first ? senderFor(first, accounts, accountId, folder).identity?.id : undefined,
    subject: one ? (/^fwd?:/i.test(one.subject) ? one.subject : `Fwd: ${one.subject}`) : `Fwd: ${tn("{count} message", "{count} messages", list.length)}`,
    attachments: list.map(messageAttachment),
    security: securityOf(...loaded),
  };
}
