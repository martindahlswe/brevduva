import { useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { refreshLabels, useLabels } from "./labels.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, useDialog } from "./ui.tsx";
import { useRun } from "./settingsKit.tsx";
import { t, tNode } from "./i18n.ts";

export function LabelSettings({ account }: { account: AccountSummary }) {
  const dialog = useDialog();
  const { labels, saved } = useLabels(account.id);
  const [name, setName] = useState("");
  const labelsRun = useRun(), searchesRun = useRun();
  const base = `/accounts/${account.id}`;
  const add = (e: React.FormEvent) => {
    e.preventDefault();
    labelsRun.run(async () => { await api(`${base}/labels`, { method: "POST", body: JSON.stringify({ name }) }); setName(""); await refreshLabels(account.id); }, t("Added the label {name}", { name: name.trim() }));
  };
  // a colour or a new name saves at once
  const patch = (slug: string, body: object) => labelsRun.run(async () => {
    try { await api(`${base}/labels/${slug}`, { method: "PATCH", body: JSON.stringify(body) }); }
    finally { await refreshLabels(account.id); } // on failure too: the field goes back to what is stored
  }, t("Saved"));
  const removeLabel = async (l: { slug: string; name: string }) => {
    if (await dialog.confirm({ title: t("Remove the label “{name}”?", { name: l.name }), message: t("It comes off every message that has it. The messages themselves stay where they are."), confirmLabel: t("Remove"), danger: true }))
      await labelsRun.run(async () => { await api(`${base}/labels/${l.slug}`, { method: "DELETE" }); await refreshLabels(account.id); }, t("Removed the label {name}", { name: l.name }));
  };
  const removeSearch = async (s: { id: string; name: string }) => {
    if (await dialog.confirm({ title: t("Remove the saved search “{name}”?", { name: s.name }), message: t("It leaves the sidebar. No messages are changed."), confirmLabel: t("Remove"), danger: true }))
      await searchesRun.run(async () => { await api(`${base}/saved-searches/${s.id}`, { method: "DELETE" }); await refreshLabels(account.id); }, t("Removed the saved search {name}", { name: s.name }));
  };
  return (
    <div className="stack">
      <section className="card">
        <h3>{t("Labels")}</h3>
        <p className="hint">{t("Tag messages with labels from the message toolbar or the list. A label is stored on the message itself, so other mail programs on this account keep it too. Click a label in the sidebar to see everything that has it, in every folder.")}</p>
        <div className="list">
          {labels.length === 0 && <EmptyState small icon="tag" title={t("No labels yet")} text={t("Add one below to tag messages.")} />}
          {labels.map((l) => (
            <div className="list-row inline" key={l.slug}>
              <input type="color" className="color-input" aria-label={t("Colour of {name}", { name: l.name })} value={l.color} onChange={(e) => patch(l.slug, { color: e.target.value })} />
              <input key={l.name} defaultValue={l.name} aria-label={t("Label name")} className="grow" onBlur={(e) => e.target.value.trim() && e.target.value !== l.name && patch(l.slug, { name: e.target.value })} />
              <button className="btn sm ghost danger" disabled={labelsRun.busy} aria-label={t("Remove {name}…", { name: l.name })} onClick={() => removeLabel(l)}><Icon name="trash" size={14} /> {t("Remove…")}</button>
            </div>
          ))}
        </div>
        <form className="row" onSubmit={add}>
          <input className="grow" value={name} onChange={(e) => setName(e.target.value)} placeholder={t("New label, for example Work")} aria-label={t("New label")} />
          <button className="btn primary" disabled={!name.trim() || labelsRun.busy}><Icon name="plus" size={16} /> {t("Add label")}</button>
        </form>
        {labelsRun.note}
      </section>
      <section className="card">
        <h3>{t("Saved searches")}</h3>
        <p className="hint">{tNode("Run a search, then choose “Save this search” in the results header. Saved searches appear in the sidebar. You can use {syntax} in any search.", { syntax: <code>label:name</code> })}</p>
        {saved.length === 0 ? <EmptyState small icon="search" title={t("No saved searches yet")} text={t("Search, then choose Save this search in the results header.")} /> : <div className="list">{saved.map((s) => (
          <div className="list-row inline" key={s.id}>
            <Icon name="search" size={16} /><div className="grow"><b>{s.name}</b><div className="hint"><code>{s.query}</code></div></div>
            <button className="btn sm ghost danger" disabled={searchesRun.busy} aria-label={t("Remove {name}…", { name: s.name })} onClick={() => removeSearch(s)}><Icon name="trash" size={14} /> {t("Remove…")}</button>
          </div>))}</div>}
        {searchesRun.note}
      </section>
    </div>
  );
}
