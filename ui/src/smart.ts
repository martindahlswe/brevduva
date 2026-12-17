import { useEffect, useSyncExternalStore } from "react";
import { api } from "./api.ts";
import { lang, t } from "./i18n.ts";
import { followJob } from "./smartJobs.ts";

/**
 * The smart features (a language model on this computer, Settings › Smart features): whether they are on and a model is
 * ready, and running one question (a job) in the background. The service does the work (brevduva-core smart.rs); this
 * starts a job, asks how it is going every half second, and can stop it. Everything the model writes is plain text:
 * it is shown as text, never as HTML.
 */

export interface CatalogModel {
  id: string; name: string; about: string; file: string; size: number; sha256: string; licence: string; page: string;
  downloaded: boolean; partial: number;
}
export interface DownloadState { model: string; status: "downloading" | "verifying" | "paused" | "failed" | "done"; received: number; total: number; error?: string }
export interface SmartStatus {
  enabled: boolean; model: string | null; models: CatalogModel[];
  file: { path: string; size: number | null; found: boolean } | null;
  download: DownloadState | null; folder: string; freeBytes: number | null; loaded: boolean;
  /** Whether this computer's processor can run the model (x86-64 needs AVX2, FMA, F16C, BMI2 and SSE4.2). Absent from older services: yes. */
  supported?: boolean;
  /** Apple's on-device model (chosen as model "apple"): absent or null where there can be none (not a Mac with Apple silicon). */
  apple?: AppleModel | null;
}
export interface AppleModel {
  status: "available" | "needsNewerMacos" | "notEligible" | "turnedOff" | "notReady" | "unavailable" | "notHere";
  /** Why it can't answer, with what to do (in English: serverText translates it). */
  reason: string | null;
  /** Whether it writes Swedish on this Mac (known only while it is available). */
  swedish: boolean;
}

export interface Summary { summary: string; decisions: string[]; questions: string[]; deadlines: string[]; replies: string[] }
export interface Action { task: string; due: string | null }
export type JobKind = "summary" | "actions" | "query";
export interface SummaryResult { summary: Summary; language: string; cut: boolean; seconds: number }
export interface ActionsResult { actions: Action[]; language: string; cut: boolean; seconds: number }
export interface QueryResult { query: string; made: string; dropped: string[]; fallback: boolean }
export interface Job<R = unknown> {
  id: string; kind: JobKind;
  status: "waiting" | "loading" | "reading" | "writing" | "done" | "failed" | "cancelled";
  tokens: number; maxTokens: number;
  /** The longest the job takes once its turn comes (the page gives up a while after). */
  maxSeconds: number;
  result?: R; error?: string;
}

// ------------------------------------------------------------------ status, shared by every view
let status: SmartStatus | null = null;
let loading: Promise<void> | null = null;
const listeners = new Set<() => void>();
const tell = () => listeners.forEach((l) => l());

export function loadSmart(): Promise<void> {
  loading ??= api<SmartStatus>("/smart").then((s) => { status = s; tell(); }).catch(() => {}).finally(() => { loading = null; });
  return loading;
}
/** Settings changed it: every view hears. */
export function setSmartStatus(s: SmartStatus) { status = s; tell(); }

/** Whether the model of this status can be used now. */
export function modelReady(s: SmartStatus | null): boolean {
  if (!s?.enabled || !s.model || s.supported === false) return false;
  if (s.model === "file") return !!s.file?.found;
  if (s.model === "apple") return s.apple?.status === "available";
  return !!s.models.find((m) => m.id === s.model)?.downloaded;
}

/** The smart features' status (loaded once, kept up to date by Settings). */
export function useSmart(): SmartStatus | null {
  const s = useSyncExternalStore((l) => { listeners.add(l); return () => listeners.delete(l); }, () => status);
  useEffect(() => { if (!status) loadSmart(); }, []);
  return s;
}
/** On, with a model to use. */
export const useSmartReady = () => modelReady(useSmart());

// ------------------------------------------------------------------ jobs
export interface Running<R> { done: Promise<Job<R>>; cancel: () => void }

/**
 * Starts a job and follows it until it ends (smartJobs.ts); `onUpdate` hears each step (and the tokens written so
 * far). `cancel` stops it, even before the service has answered with its id.
 */
export function runJob<R>(body: { kind: JobKind; messageIds?: string[]; question?: string; accountId?: string; refresh?: boolean }, onUpdate: (j: Job<R>) => void): Running<R> {
  return followJob<Job<R>>({
    start: () => api<{ job: Job<R> }>("/smart/jobs", { method: "POST", body: JSON.stringify(body) }).then((r) => r.job),
    get: (id) => api<Job<R>>(`/smart/jobs/${id}`),
    stop: (id) => api(`/smart/jobs/${id}`, { method: "DELETE" }),
  }, onUpdate);
}

/** What a running job is doing, in words (`doing` already in the app's language). */
export function jobWords(j: Job | null, doing: string): string {
  if (!j) return t("Starting…");
  switch (j.status) {
    case "waiting": return t("Waiting for the model to finish another answer…");
    case "loading": return t("Loading the model…");
    case "reading": return t("Reading the messages…");
    case "writing": return j.tokens ? t("{doing}… ({percent}% of the longest answer)", { doing, percent: Math.round((100 * j.tokens) / Math.max(1, j.maxTokens)) }) : t("{doing}…", { doing });
    default: return "";
  }
}

export const fmtGB = (n: number) => { const g = (n / 1e9).toFixed(1); return `${lang() === "sv" ? g.replace(".", ",") : g} GB`; };
