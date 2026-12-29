import { Icon } from "./icons.tsx";
import { useEffect, useState } from "react";
import { api } from "./api.ts";
import { useDialog } from "./ui.tsx";
import { useRun } from "./settingsKit.tsx";
import { MeaningSettings } from "./MeaningSearch.tsx";
import { setPref, usePref } from "./prefs.ts";
import { serverText, t } from "./i18n.ts";
import { fmtGB, loadSmart, modelReady, setSmartStatus, SMART_FEATURES, useSmart, type CatalogModel, type SmartStatus } from "./smart.ts";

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

  const pathRow = (
    <div className="row smart-path-row">
      <input className="grow" aria-label={t("Model file path")} placeholder={t("/path/to/model.gguf")} value={path} spellCheck={false} onChange={(e) => setPath(e.target.value)} />
      <button className="btn sm" disabled={busy || unsupported || !path.trim() || path === s.file?.path} onClick={() => applyFile(path.trim())}>{t("Use this file")}</button>
    </div>
  );
  return (
    <>
      <section className="card">
        <h3 className="same">{t("Smart features")}</h3>
        <label className="check-row">
          <input type="checkbox" checked={s.enabled} disabled={busy || unsupported} onChange={(e) => patch({ enabled: e.target.checked }, e.target.checked ? t("Smart features are on") : t("Smart features are off"))} />
          <span><b>{t("Use smart features")}</b>
            <span className="field-hint">{t("A language model on this computer does the work. Your mail never leaves it, encrypted mail included.")}</span></span>
        </label>
        {unsupported && <div className="note warning">{t("This computer's processor can't run the language model: it needs one from about 2013 or later (with AVX2, FMA, F16C, BMI2 and SSE4.2).")}</div>}
        <p className="hint">{s.enabled
          ? t("The model can be wrong. Its answers are marked “Made on this computer”; check them against the messages before you act on them. Its summaries and lists are kept on this computer, encrypted, and deleted when you turn this off.")
          : t("When this is on you choose a model to download and which features you want: summaries, replies, to-do lists, writing help, translation, plain-word search and filters, meetings and signatures. The model can be wrong, so its answers are marked.")}</p>
        {note}
      </section>

      {s.enabled && <><FeatureSwitches /><MeaningSettings /></>}

      {/* while off, only for the models still taking up room here, to delete them */}
      {(s.enabled || going || s.models.some((m) => !m.embeds && (m.downloaded || m.partial > 0))) && <section className="card">
        <h3>{t("Model")}</h3>
        <p className="hint">
          {t("Open models from Qwen, under the Apache 2.0 licence, downloaded from Qwen's own page on Hugging Face and checked before use.")}
          {s.freeBytes != null && <> {t("Free space on this computer: {size}.", { size: fmtGB(s.freeBytes) })}</>}
        </p>
        <div className="list" role="radiogroup" aria-label={t("Model")}>
          {s.models.filter((m) => !m.embeds).map((m) => {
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
                    <><span className="chip ok">{t("Downloaded")}</span><button className="btn sm danger" disabled={busy} aria-label={t("Delete {name}…", { name: m.name })} onClick={() => remove(m)}>{t("Delete…")}</button></>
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
          <div className="list-row smart-model">
            <label className="check-row">
              <input type="radio" name="smart-model" checked={s.model === "file"} disabled={busy || !s.file?.found} onChange={() => s.file && applyFile(s.file.path)} />
              <span><b>{t("A model file you already have")}</b>
                <span className="field-hint">{t("Any instruct model in GGUF format that llama.cpp can run. Its licence is yours to check.")}</span></span>
            </label>
            {/* one way to pick it: the system's file chooser in the desktop app (its path typed in, folded away, for those
                who'd rather), or the path alone where there is no chooser */}
            {tauri && <div className="row list-row-actions">
              <button className="btn sm" disabled={busy || unsupported} onClick={chooseFile}>{t("Choose a file…")}</button>
            </div>}
            {tauri ? (
              <details className="manual smart-path">
                <summary><Icon name="chevronRight" size={14} />{t("Or type its path")}</summary>
                {pathRow}
              </details>
            ) : pathRow}
            {s.file && !s.file.found && <div className="note warning">{t("The file {path} is no longer there.", { path: s.file.path })}</div>}
          </div>
        </div>
        {s.enabled && !modelReady(s) && <div className="note warning">{t("Smart features are on, but no model is ready yet: download one, or choose a file.")}</div>}
        <p className="hint sm">{t("Models are kept in {folder}. The model stays in memory for a few minutes after it is used, then is let go.", { folder: s.folder })}</p>
      </section>}
    </>
  );
}

/** Each smart feature on or off: what runs only when you ask, and what runs by itself when you open a message. A
 *  feature turned off shows no button or line anywhere and never gives your mail to the model. */
function FeatureSwitches() {
  const group = (byItself: boolean) => SMART_FEATURES.filter((f) => !!f.byItself === byItself);
  // (the list never changes, so one hook for each is called in the same order every time)
  const states = SMART_FEATURES.map((f) => usePref(f.key)[0]); // eslint-disable-line react-hooks/rules-of-hooks
  const allOn = states.every((v) => v !== false);
  return (
    <section className="card smart-features" aria-label={t("What they do")}>
      <div className="row">
        <h3 style={{ margin: 0 }}>{t("What they do")}</h3>
        <span className="spacer" />
        {!allOn && <button className="btn sm ghost" onClick={() => SMART_FEATURES.forEach((f) => setPref(f.key, true))}>{t("Turn all on")}</button>}
      </div>
      <p className="hint">{t("Turn off what you don't use. A feature that is off shows nothing and never gives your mail to the model.")}</p>
      <h4 className="smart-features-group">{t("Only when you ask")}</h4>
      {group(false).map((f) => <FeatureSwitch key={f.key} f={f} />)}
      <h4 className="smart-features-group">{t("By itself, when you open a message")}</h4>
      {group(true).map((f) => <FeatureSwitch key={f.key} f={f} />)}
    </section>
  );
}

function FeatureSwitch({ f }: { f: (typeof SMART_FEATURES)[number] }) {
  const [on, set] = usePref(f.key);
  return (
    <label className="check-row smart-feature">
      <input type="checkbox" checked={on !== false} onChange={(e) => set(e.target.checked)} />
      <Icon name={f.icon} size={16} />
      <span><b>{t(f.name)}</b><span className="field-hint">{t(f.about)}</span></span>
    </label>
  );
}
