import { useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { Field, FoldCard, useLoad, useRun, useUnsaved } from "./settingsKit.tsx";
import { t } from "./i18n.ts";

type Authserv = { ids: string[]; host: string; environment: string[]; suggestion: string | null; trusted: string[] };

/** Mail server names as the core accepts them: letters, digits, dots and hyphens, several separated by commas. */
const validNames = (s: string) => s.length <= 2000
  && s.split(",").map((x) => x.trim().replace(/\.$/, "")).filter(Boolean).every((x) => /^[A-Za-z0-9_][A-Za-z0-9._-]{0,252}$/.test(x));

/**
 * The account's mail server name: the name its own receiving server writes when it checks a sender (SPF, DKIM, DMARC).
 * Only results under that name are believed; a suggestion from recent mail is shown, and saved only when confirmed.
 */
export function AuthservSettings({ account }: { account: AccountSummary }) {
  const [st, setSt] = useState<Authserv | null>(null);
  const [text, setText] = useState("");
  const { run, busy, note } = useRun();
  const show = (x: Authserv) => { setSt(x); setText(x.ids.join(", ")); };
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const loaded = useLoad(() => api<Authserv>(`/accounts/${account.id}/authserv`).then(show), [account.id]);
  const save = (ids: string) => run(async () => {
    show(await api<Authserv>(`/accounts/${account.id}/authserv`, { method: "PUT", body: JSON.stringify({ ids }) }));
  }, t("Saved"));
  const valid = validNames(text);
  const changed = !!st && text.trim() !== st.ids.join(", ");
  // a name typed and not saved is asked about before leaving the page, as the other forms' edits are
  useUnsaved(changed, t("the mail server name"));
  const suggestion = st?.suggestion ?? "";
  // folded away (few need it), unless a name is set or one is suggested: then it is worth seeing
  return (
    <FoldCard title={t("Mail server name")} about={t("Whose sender checks (SPF, DKIM, DMARC) are believed.")} open={(!!st && (st.ids.length > 0 || !!suggestion)) || !!loaded.error}>
      {loaded.view(t("Loading the mail server name…"))}
      <p className="hint">
        {t("The name your own mail server writes when it checks a sender (SPF, DKIM and DMARC). Only results with this name are believed when the app decides whether a sender is who they say, for example before loading images by themselves, updating an invitation or offering one-click unsubscribe. A wrong name would let senders vouch for themselves, so only enter the name your mail provider gives.")}
      </p>
      {st && st.environment.length > 0 && <p className="hint">{t("Set on this computer by the BREVDUVA_AUTHSERV_ID environment variable ({names}), which decides over this setting.", { names: st.environment.join(", ") })}</p>}
      {st && st.host && st.trusted.length === 0 && (
        <p className="hint">{t("Not confirmed yet: recent mail in your Inbox doesn't show that your mail server writes the name {host}. Until it does, senders show as not checked, and only failed checks give a warning. If your mail provider gives another name, enter it here.", { host: st.host })}</p>
      )}
      <Field label={t("Mail server name")} hint={st ? t("Leave it empty to use the incoming mail server's name ({host}). Separate several names with commas.", { host: st.host }) : undefined}>
        <input className="w-medium" placeholder={st?.host || "mx.example.com"} value={text} disabled={busy || !st} spellCheck={false} autoComplete="off"
          aria-invalid={!valid || undefined} onChange={(e) => setText(e.target.value)} />
      </Field>
      {!valid && <div className="note error" role="alert">{t("Enter a mail server name such as mx.example.com: letters, digits, dots and hyphens, no spaces.")}</div>}
      <div className="row">
        <button className="btn primary" disabled={busy || !changed || !valid} onClick={() => save(text)}>{t("Save")}</button>
      </div>
      {suggestion && (
        <div className="row">
          <span className="hint">{t("Most of the recent mail in your Inbox was checked by a server calling itself {name}. If that is your mail provider's server, use it.", { name: suggestion })}</span>
          <button className="btn" disabled={busy} onClick={() => save(suggestion)}>{t("Use {name}", { name: suggestion })}</button>
        </div>
      )}
      {note}
    </FoldCard>
  );
}
