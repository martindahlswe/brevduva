import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { useDialog } from "./ui.tsx";
import { useRun } from "./settingsKit.tsx";
import { fmtGB, loadSmart, modelReady, setSmartStatus, useSmart, type CatalogModel, type SmartStatus } from "./smart.ts";

/** The desktop app's own open dialog for a model file (the page can't learn a chosen file's path by itself). */
const tauri: { invoke: (cmd: string, args?: object) => Promise<unknown> } | undefined = (window as any).__TAURI_INTERNALS__;

/** Settings › Smart features: on or off, the model (downloaded here, or a file you have), and what it means for your mail. */
export function SmartSettings() {
  const s = useSmart();
  const dialog = useDialog();
  const { run, busy, note } = useRun();
  const [path, setPath] = useState("");
  const call = (p: string, init?: RequestInit, ok?: string) => run(async () => setSmartStatus(await api<SmartStatus>(p, init)), ok);
  const patch = (body: object, ok?: string) => call("/smart", { method: "PATCH", body: JSON.stringify(body) }, ok);

  // a download going on: how far it is, every second
  const going = s?.download && (s.download.status === "downloading" || s.download.status === "verifying");
  useEffect(() => {
    if (!going) return;
    const t = setInterval(() => { loadSmart(); }, 1000);
    return () => clearInterval(t);
  }, [going]);
  useEffect(() => { loadSmart(); }, []);
  useEffect(() => { if (s?.file?.path) setPath(s.file.path); }, [s?.file?.path]);

  if (!s) return <section className="card"><span className="hint">Loading…</span></section>;

  const download = (m: CatalogModel) => run(async () => {
    setSmartStatus(await api<SmartStatus>(`/smart/models/${m.id}/download`, { method: "POST" }));
    if (s.model !== m.id && s.model !== "file") await patch({ model: m.id });
  });
  const remove = async (m: CatalogModel) => {
    if (await dialog.confirm({ title: `Delete ${m.name}?`, message: `This frees ${fmtGB(m.size)}. You can download it again later.`, confirmLabel: "Delete", danger: true }))
      await call(`/smart/models/${m.id}`, { method: "DELETE" }, "Model deleted");
  };
  const chooseFile = async () => {
    const picked = tauri ? await tauri.invoke("pick_model_file").catch(() => null) as string | null : null;
    if (picked) { setPath(picked); await applyFile(picked); }
  };
  const applyFile = (p: string) => call("/smart/file", { method: "PUT", body: JSON.stringify({ path: p }) }, "This model file is used now");
  const dl = s.download;

  return (
    <>
      <section className="card">
        <h3>Smart features</h3>
        <p className="hint">
          A language model on this computer can summarize a conversation, suggest short replies, list what you need to do, and turn a
          question in plain words into a search. It runs here: your mail never leaves this computer, and nothing is sent to any service.
          The model is downloaded only when you press Download.
        </p>
        <label className="check-row">
          <input type="checkbox" checked={s.enabled} disabled={busy} onChange={(e) => patch({ enabled: e.target.checked }, e.target.checked ? "Smart features are on" : "Smart features are off")} />
          <span><b>Use smart features</b>
            <span className="field-hint">Summaries and lists of things to do are kept on this computer, encrypted, so a conversation opens with them at once. Turning this off deletes them.</span></span>
        </label>
        <div className="note">
          <b>Encrypted mail</b> is included: it is decrypted on this computer, as when you read it, and given to the model here. What the
          model writes about it is stored encrypted, like everything else this app keeps.
        </div>
        <p className="hint">The model can be wrong. Its answers are marked “Made on this computer”; check them against the messages before you act on them.</p>
        {note}
      </section>

      <section className="card">
        <h3>Model</h3>
        <p className="hint">
          Open models from Qwen, under the Apache 2.0 licence, downloaded from Qwen's own page on Hugging Face and checked before use.
          {s.freeBytes != null && <> Free space on this computer: {fmtGB(s.freeBytes)}.</>}
        </p>
        <div className="list" role="radiogroup" aria-label="Model">
          {s.models.map((m) => {
            const mine = dl?.model === m.id ? dl : null;
            const pct = mine ? Math.floor((100 * mine.received) / Math.max(1, mine.total)) : 0;
            return (
              <div key={m.id} className="list-row smart-model">
                <label className="check-row">
                  <input type="radio" name="smart-model" checked={s.model === m.id} disabled={busy} onChange={() => patch({ model: m.id })} />
                  <span><b>{m.name}</b> <span className="hint">{fmtGB(m.size)} · {m.licence} · <a href={m.page} target="_blank" rel="noreferrer noopener">model page</a></span>
                    <span className="field-hint">{m.about}</span></span>
                </label>
                <div className="row list-row-actions">
                  {m.downloaded ? (
                    <><span className="chip ok">Downloaded</span><button className="btn sm danger" disabled={busy} onClick={() => remove(m)}>Delete…</button></>
                  ) : mine && (mine.status === "downloading" || mine.status === "verifying") ? (
                    <>
                      <div className="progress smart-progress" role="progressbar" aria-label={`Downloading ${m.name}`} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${pct}%` }} /></div>
                      <span className="hint sm">{mine.status === "verifying" ? "Checking the file…" : `${fmtGB(mine.received)} of ${fmtGB(mine.total)}`}</span>
                      {mine.status === "downloading" && <>
                        <button className="btn sm" onClick={() => call("/smart/download/pause", { method: "POST" })}>Pause</button>
                        <button className="btn sm" onClick={() => call("/smart/download/cancel", { method: "POST" })}>Cancel</button>
                      </>}
                    </>
                  ) : (
                    <>
                      {(m.partial > 0 || mine?.status === "paused") && <span className="hint sm">{fmtGB(mine?.received ?? m.partial)} of {fmtGB(m.size)} so far</span>}
                      <button className="btn sm" disabled={busy || !!going} onClick={() => download(m)}>{m.partial > 0 ? "Resume" : "Download"}</button>
                      {(m.partial > 0 || mine) && <button className="btn sm" disabled={busy} onClick={() => call("/smart/download/cancel", { method: "POST" })}>Cancel</button>}
                    </>
                  )}
                </div>
                {mine?.status === "failed" && <div className="note error" role="alert">{mine.error}</div>}
              </div>
            );
          })}
          <div className="list-row smart-model">
            <label className="check-row">
              <input type="radio" name="smart-model" checked={s.model === "file"} disabled={busy || !s.file?.found} onChange={() => s.file && applyFile(s.file.path)} />
              <span><b>A model file you already have</b>
                <span className="field-hint">Any instruct model in GGUF format that llama.cpp can run. Its licence is yours to check.</span></span>
            </label>
            <div className="row list-row-actions">
              {tauri && <button className="btn sm" disabled={busy} onClick={chooseFile}>Use a model file I already have…</button>}
              <input className="grow" style={{ flex: "1 1 220px" }} aria-label="Model file path" placeholder="/path/to/model.gguf" value={path} spellCheck={false} onChange={(e) => setPath(e.target.value)} />
              <button className="btn sm" disabled={busy || !path.trim() || path === s.file?.path} onClick={() => applyFile(path.trim())}>Use this file</button>
            </div>
            {s.file && !s.file.found && <div className="note warning">The file {s.file.path} is no longer there.</div>}
          </div>
        </div>
        {s.enabled && !modelReady(s) && <div className="note warning">Smart features are on, but no model is ready yet: download one, or choose a file.</div>}
        <p className="hint sm">Models are kept in {s.folder}. The model stays in memory for a few minutes after it is used, then is let go.</p>
      </section>
    </>
  );
}
