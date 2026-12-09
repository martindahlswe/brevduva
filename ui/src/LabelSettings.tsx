import { useState } from "react";
import type { AccountSummary } from "@brevduva/shared";
import { api } from "./api.ts";
import { refreshLabels, useLabels } from "./labels.ts";
import { Icon } from "./icons.tsx";
import { EmptyState, useDialog } from "./ui.tsx";
import { useRun } from "./settingsKit.tsx";

export function LabelSettings({ account }: { account: AccountSummary }) {
  const dialog = useDialog();
  const { labels, saved } = useLabels(account.id);
  const [name, setName] = useState("");
  const labelsRun = useRun(), searchesRun = useRun();
  const base = `/accounts/${account.id}`;
  const add = (e: React.FormEvent) => {
    e.preventDefault();
    labelsRun.run(async () => { await api(`${base}/labels`, { method: "POST", body: JSON.stringify({ name }) }); setName(""); await refreshLabels(account.id); }, `Added the label ${name.trim()}`);
  };
  // a colour or a new name saves at once
  const patch = (slug: string, body: object) => labelsRun.run(async () => {
    try { await api(`${base}/labels/${slug}`, { method: "PATCH", body: JSON.stringify(body) }); }
    finally { await refreshLabels(account.id); } // on failure too: the field goes back to what is stored
  }, "Saved");
  const removeLabel = async (l: { slug: string; name: string }) => {
    if (await dialog.confirm({ title: `Remove the label “${l.name}”?`, message: "It comes off every message that has it. The messages themselves stay where they are.", confirmLabel: "Remove", danger: true }))
      await labelsRun.run(async () => { await api(`${base}/labels/${l.slug}`, { method: "DELETE" }); await refreshLabels(account.id); }, `Removed the label ${l.name}`);
  };
  const removeSearch = async (s: { id: string; name: string }) => {
    if (await dialog.confirm({ title: `Remove the saved search “${s.name}”?`, message: "It leaves the sidebar. No messages are changed.", confirmLabel: "Remove", danger: true }))
      await searchesRun.run(async () => { await api(`${base}/saved-searches/${s.id}`, { method: "DELETE" }); await refreshLabels(account.id); }, `Removed the saved search ${s.name}`);
  };
  return (
    <div className="stack">
      <section className="card">
        <h3>Labels</h3>
        <p className="hint">Tag messages with labels from the message toolbar or the list. A label is stored on the message itself, so other mail programs on this account keep it too. Click a label in the sidebar to see everything that has it, in every folder.</p>
        <div className="list">
          {labels.length === 0 && <EmptyState small icon="tag" title="No labels yet" text="Add one below to tag messages." />}
          {labels.map((l) => (
            <div className="list-row inline" key={l.slug}>
              <input type="color" className="color-input" aria-label={`Colour of ${l.name}`} value={l.color} onChange={(e) => patch(l.slug, { color: e.target.value })} />
              <input key={l.name} defaultValue={l.name} aria-label="Label name" className="grow" onBlur={(e) => e.target.value.trim() && e.target.value !== l.name && patch(l.slug, { name: e.target.value })} />
              <button className="btn sm ghost danger" disabled={labelsRun.busy} onClick={() => removeLabel(l)}><Icon name="trash" size={14} /> Remove…</button>
            </div>
          ))}
        </div>
        <form className="row" onSubmit={add}>
          <input className="grow" value={name} onChange={(e) => setName(e.target.value)} placeholder="New label, for example Work" aria-label="New label" />
          <button className="btn primary" disabled={!name.trim() || labelsRun.busy}><Icon name="plus" size={16} /> Add label</button>
        </form>
        {labelsRun.note}
      </section>
      <section className="card">
        <h3>Saved searches</h3>
        <p className="hint">Run a search, then choose "Save this search" in the results header. Saved searches appear in the sidebar. You can use <code>label:name</code> in any search.</p>
        {saved.length === 0 ? <EmptyState small icon="search" title="No saved searches yet" text="Search, then choose Save this search in the results header." /> : <div className="list">{saved.map((s) => (
          <div className="list-row inline" key={s.id}>
            <Icon name="search" size={16} /><div className="grow"><b>{s.name}</b><div className="hint"><code>{s.query}</code></div></div>
            <button className="btn sm ghost danger" disabled={searchesRun.busy} onClick={() => removeSearch(s)}><Icon name="trash" size={14} /> Remove…</button>
          </div>))}</div>}
        {searchesRun.note}
      </section>
    </div>
  );
}
