import { fmtDateTime } from "./format.ts";
import { desktop } from "./embed.ts";
import { lang, t } from "./i18n.ts";
/** Message documents outside the reader: which attachments can be previewed, the policy for a message body, printing. */

export const canPreview = (type: string) =>
  /^(image\/(png|jpe?g|gif|webp|bmp|avif)|application\/pdf|text\/(plain|csv|markdown)|audio\/(mpeg|mp4|ogg|wav|webm)|video\/(mp4|webm|ogg))$/i.test(type.split(";")[0]!.trim());

/** The policy for a document showing a message body: nothing loads from elsewhere unless remote images were allowed. */
export const mailCsp = (allowImages: boolean) => `default-src 'none'; img-src data: ${allowImages ? "https: http:" : ""}; style-src 'unsafe-inline'`;

/** Print a message: its header block and body, in a clean page (remote images only when they were allowed in the reader). */
export function printMessage(m: { subject: string; fromName: string; fromAddr: string; to: { name: string; address: string }[]; cc: { name: string; address: string }[]; date: string; html: string | null; text: string }, allowImages = false) {
  const esc = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]!));
  const who = (l: { name: string; address: string }[]) => l.map((a) => esc(a.name ? `${a.name} <${a.address}>` : a.address)).join(", ");
  const body = m.html ?? `<pre style="white-space:pre-wrap;font:inherit">${esc(m.text)}</pre>`;
  const doc = `<!doctype html><html lang="${lang()}"><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${mailCsp(allowImages)}"><title>${esc(m.subject || t("Message"))}</title>
<style>body{font:13px/1.5 system-ui,sans-serif;color:#000;margin:24px}h1{font-size:18px;margin:0 0 10px}table{border-collapse:collapse;margin-bottom:14px;border-bottom:1px solid #999;width:100%}th{text-align:left;color:#555;font-weight:600;padding:2px 12px 2px 0;white-space:nowrap;vertical-align:top;width:1%}td{padding:2px 0}img{max-width:100%}</style>
<h1>${esc(m.subject || t("(no subject)"))}</h1>
<table><tr><th>${esc(t("From"))}</th><td>${esc(m.fromName ? `${m.fromName} <${m.fromAddr}>` : m.fromAddr)}</td></tr><tr><th>${esc(t("Date"))}</th><td>${esc(fmtDateTime(new Date(m.date)))}</td></tr><tr><th>${esc(t("To"))}</th><td>${who(m.to)}</td></tr>${m.cc.length ? `<tr><th>${esc(t("Cc"))}</th><td>${who(m.cc)}</td></tr>` : ""}</table>${body}`;
  // the Mac app prints it in a window of its own (its webview ignores print() in the page); elsewhere a hidden frame
  if (desktop?.printDocument) {
    desktop.printDocument(doc, m.subject || t("Message")).catch(() => printInFrame(doc));
    return;
  }
  printInFrame(doc);
}

function printInFrame(doc: string) {
  const f = document.createElement("iframe");
  f.style.cssText = "position:fixed;right:0;bottom:0;width:0;height:0;border:0";
  f.setAttribute("sandbox", "allow-same-origin allow-modals"); // no scripts from the message can run
  f.srcdoc = doc;
  f.onload = () => { f.contentWindow?.focus(); f.contentWindow?.print(); setTimeout(() => f.remove(), 2000); };
  document.body.appendChild(f);
}
