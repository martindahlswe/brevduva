import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { useDialog } from "./ui.tsx";
import { useRun } from "./settingsKit.tsx";
import { serverText, t, tNode } from "./i18n.ts";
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
    const timer = setInterval(() => { loadSmart(); }, 1000);
    return () => clearInterval(timer);
  }, [going]);
  useEffect(() => { loadSmart(); }, []);
  useEffect(() => { if (s?.file?.path) setPath(s.file.path); }, [s?.file?.path]);

  if (!s) return <section className="card"><span className="hint">{t("Loading…")}</span></section>;

  const download = (m: CatalogModel) => run(async () => {
    setSmartStatus(await api<SmartStatus>(`/smart/models/${m.id}/download`, { method: "POST" }));
    if (s.model !== m.id && s.model !== "file") await patch({ model: m.id });
  });
  const remove = async (m: CatalogModel) => {
    if (await dialog.confirm({ title: t("Delete {name}?", { name: m.name }), message: t("This frees {size}. You can download it again later.", { size: fmtGB(m.size) }), confirmLabel: t("Delete"), danger: true }))
      await call(`/smart/models/${m.id}`, { method: "DELETE" }, t("Model deleted"));
  };
  const chooseFile = async () => {
    const picked = tauri ? await tauri.invoke("pick_model_file").catch(() => null) as string | null : null;
    if (picked) { setPath(picked); await applyFile(picked); }
  };
  const applyFile = (p: string) => call("/smart/file", { method: "PUT", body: JSON.stringify({ path: p }) }, t("This model file is used now"));
  const dl = s.download;
  // a processor the engine can't run on: nothing to download or choose (the server refuses it too)
  const unsupported = s.supported === false;

  return (
    <>
      <section className="card">
        <h3>{t("Smart features")}</h3>
        <p className="hint">
          {t("A language model on this computer can summarize a conversation, suggest short replies, list what you need to do, and turn a question in plain words into a search. It runs here: your mail never leaves this computer, and nothing is sent to any service. The model is downloaded only when you press Download.")}
        </p>
        <label className="check-row">
          <input type="checkbox" checked={s.enabled} disabled={busy || s.supported === false} onChange={(e) => patch({ enabled: e.target.checked }, e.target.checked ? t("Smart features are on") : t("Smart features are off"))} />
          <span><b>{t("Use smart features")}</b>
            <span className="field-hint">{t("Summaries and lists of things to do are kept on this computer, encrypted, so a conversation opens with them at once. Turning this off deletes them.")}</span></span>
        </label>
        {s.supported === false && <div className="note warning">{t("This computer's processor can't run the language model: it needs one from about 2013 or later (with AVX2, FMA, F16C, BMI2 and SSE4.2).")}</div>}
        <div className="note">
          {tNode("{encrypted} is included: it is decrypted on this computer, as when you read it, and given to the model here. What the model writes about it is stored encrypted, like everything else this app keeps.", { encrypted: <b>{t("Encrypted mail")}</b> })}
        </div>
        <p className="hint">{t("The model can be wrong. Its answers are marked “Made on this computer”; check them against the messages before you act on them.")}</p>
        {note}
      </section>

      <section className="card">
        <h3>{t("Model")}</h3>
        <p className="hint">
          {t("Open models from Qwen, under the Apache 2.0 licence, downloaded from Qwen's own page on Hugging Face and checked before use.")}
          {s.freeBytes != null && <> {t("Free space on this computer: {size}.", { size: fmtGB(s.freeBytes) })}</>}
        </p>
        <div className="list" role="radiogroup" aria-label={t("Model")}>
          {s.models.map((m) => {
            const mine = dl?.model === m.id ? dl : null;
            const pct = mine ? Math.floor((100 * mine.received) / Math.max(1, mine.total)) : 0;
            return (
              <div key={m.id} className="list-row smart-model">
                <label className="check-row">
                  <input type="radio" name="smart-model" checked={s.model === m.id} disabled={busy} onChange={() => patch({ model: m.id })} />
                  <span><b>{m.name}</b> <span className="hint">{fmtGB(m.size)} · {m.licence} · <a href={m.page} target="_blank" rel="noreferrer noopener">{t("model page")}</a></span>
                    <span className="field-hint">{serverText(m.about)}</span></span>
                </label>
                <div className="row list-row-actions">
                  {m.downloaded ? (
                    <><span className="chip ok">{t("Downloaded")}</span><button className="btn sm danger" disabled={busy} onClick={() => remove(m)}>{t("Delete…")}</button></>
                  ) : mine && (mine.status === "downloading" || mine.status === "verifying") ? (
                    <>
                      <div className="progress smart-progress" role="progressbar" aria-label={t("Downloading {name}", { name: m.name })} aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}><div style={{ width: `${pct}%` }} /></div>
                      <span className="hint sm">{mine.status === "verifying" ? t("Checking the file…") : t("{received} of {total}", { received: fmtGB(mine.received), total: fmtGB(mine.total) })}</span>
                      {mine.status === "downloading" && <>
                        <button className="btn sm" onClick={() => call("/smart/download/pause", { method: "POST" })}>{t("Pause")}</button>
                        <button className="btn sm" onClick={() => call("/smart/download/cancel", { method: "POST" })}>{t("Cancel")}</button>
                      </>}
                    </>
                  ) : (
                    <>
                      {(m.partial > 0 || mine?.status === "paused") && <span className="hint sm">{t("{received} of {total} so far", { received: fmtGB(mine?.received ?? m.partial), total: fmtGB(m.size) })}</span>}
                      <button className="btn sm" disabled={busy || !!going || unsupported} onClick={() => download(m)}>{m.partial > 0 ? t("Resume") : t("Download")}</button>
                      {(m.partial > 0 || mine) && <button className="btn sm" disabled={busy} onClick={() => call("/smart/download/cancel", { method: "POST" })}>{t("Cancel")}</button>}
                    </>
                  )}
                </div>
                {mine?.status === "failed" && <div className="note error" role="alert">{serverText(mine.error)}</div>}
              </div>
            );
          })}
          {s.apple && (() => {
            const a = s.apple;
            const ready = a.status === "available";
            return (
              <div className="list-row smart-model">
                <label className="check-row">
                  <input type="radio" name="smart-model" checked={s.model === "apple"} disabled={busy || unsupported || (!ready && s.model !== "apple")} onChange={() => patch({ model: "apple" })} />
                  <span><b>{t("Apple Intelligence (on this Mac)")}</b> <span className="hint">{t("Built into macOS · nothing to download")}</span>
                    <span className="field-hint">{t("Apple's own model on this Mac. Your mail is not sent to Apple or anyone else: only the model on this Mac is used.")}
                      {ready && !a.swedish && <> {t("It doesn't write Swedish on this Mac, so Swedish mail needs one of the other models.")}</>}</span></span>
                </label>
                {ready && <div className="row list-row-actions"><span className="chip ok">{t("Ready")}</span></div>}
                {!ready && a.reason && <div className="note warning">{serverText(a.reason)}</div>}
              </div>
            );
          })()}
          <div className="list-row smart-model">
            <label className="check-row">
              <input type="radio" name="smart-model" checked={s.model === "file"} disabled={busy || !s.file?.found} onChange={() => s.file && applyFile(s.file.path)} />
              <span><b>{t("A model file you already have")}</b>
                <span className="field-hint">{t("Any instruct model in GGUF format that llama.cpp can run. Its licence is yours to check.")}</span></span>
            </label>
            <div className="row list-row-actions">
              {tauri && <button className="btn sm" disabled={busy || unsupported} onClick={chooseFile}>{t("Use a model file I already have…")}</button>}
              <input className="grow" style={{ flex: "1 1 220px" }} aria-label={t("Model file path")} placeholder={t("/path/to/model.gguf")} value={path} spellCheck={false} onChange={(e) => setPath(e.target.value)} />
              <button className="btn sm" disabled={busy || unsupported || !path.trim() || path === s.file?.path} onClick={() => applyFile(path.trim())}>{t("Use this file")}</button>
            </div>
            {s.file && !s.file.found && <div className="note warning">{t("The file {path} is no longer there.", { path: s.file.path })}</div>}
          </div>
        </div>
        {s.enabled && !modelReady(s) && <div className="note warning">{t("Smart features are on, but no model is ready yet: download one, or choose a file.")}</div>}
        <p className="hint sm">{t("Models are kept in {folder}. The model stays in memory for a few minutes after it is used, then is let go.", { folder: s.folder })}</p>
      </section>
    </>
  );
}
