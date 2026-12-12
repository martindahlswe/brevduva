import { useState } from "react";
import { Icon } from "./icons.tsx";
import type { LinkIssue } from "./linkCheck.ts";
import { serverText, t, tNode } from "./i18n.ts";

export interface Warning { kind: string; level: "bad" | "warn"; message: string }

/** Why a message may not be what it seems: failed sender checks, a look-alike sender, links that lie. */
export function PhishingBanner({ warnings, links }: { warnings: Warning[]; links: LinkIssue[] }) {
  const [hidden, setHidden] = useState(false);
  if (hidden || (!warnings.length && !links.length)) return null;
  const bad = warnings.some((w) => w.level === "bad") || links.length > 0;
  return (
    <div className={`sec ${bad ? "bad" : "warn"}`}>
      <Icon name="shieldAlert" size={17} />
      <div style={{ flex: 1, minWidth: 0 }}>
        <b>{t("Be careful with this message")}</b>
        <ul className="warn-list">
          {warnings.map((w, i) => <li key={i}>{serverText(w.message)}</li>)}
          {links.length > 0 && <li>{tNode("It has links that do not go where they say: {links}. They are outlined in red below, and asking before they open.", { links: links.map((l, i) => <span key={i}>{i ? "; " : ""}{tNode("{text} goes to {to}", { text: <code>{l.text || l.to}</code>, to: <b>{l.to}</b> })}</span>) })}</li>}
        </ul>
        <div className="hint">{t("Do not enter passwords or payment details, and do not open attachments, unless you are sure it is genuine. Check with the sender another way.")}</div>
      </div>
      <button className="btn sm ghost" onClick={() => setHidden(true)}>{t("Dismiss")}</button>
    </div>
  );
}
