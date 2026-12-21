import { useEffect, useSyncExternalStore } from "react";
import { api } from "./api.ts";
import { lang, N_, t } from "./i18n.ts";
import { usePref, type Prefs } from "./prefs.ts";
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
  /** search by meaning's model (MeaningSearch.tsx): never one to choose for answers */
  embeds?: boolean;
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
export type JobKind = "summary" | "actions" | "query" | "write" | "event" | "catchup" | "prep" | "filter" | "signature";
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
  loading ??= api<SmartStatus>("/smart").then(setSmartStatus).catch(() => {}).finally(() => { loading = null; });
  return loading;
}
/** Settings changed it: every view hears, in every window of the app (Settings is a window of its own in the desktop
 *  app: without this the mail window went on thinking the smart features were off until the app was restarted). */
export function setSmartStatus(s: SmartStatus) {
  status = s; tell();
  others?.postMessage(s);
}
/** The other windows of the app. One channel both tells and hears: it never hears what it told itself. */
const others: BroadcastChannel | null = (() => {
  try {
    const ch = new BroadcastChannel("brevduva.smart");
    ch.onmessage = (e: MessageEvent<SmartStatus>) => { if (e.data && typeof e.data === "object") { status = e.data; tell(); } };
    // (in Node, where the tests run, a channel left open keeps the process from ending; browsers have no unref)
    (ch as unknown as { unref?: () => void }).unref?.();
    return ch;
  } catch { return null; } // (no BroadcastChannel: one window only)
})();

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

/** One smart feature, which can be turned off on its own (Settings › Smart features). */
export type SmartFeature = "smartSummary" | "smartActions" | "smartWriting" | "smartTranslate" | "smartSearch" | "smartCatchUp" | "smartEventHints" | "smartMeetingPrep" | "smartFilters" | "smartSignatures";
/** The features as Settings lists them: those that run only when asked, then the one that runs by itself. */
export const SMART_FEATURES: { key: SmartFeature & keyof Prefs; icon: "list" | "check" | "edit" | "thread" | "search" | "inbox" | "calendar" | "filter" | "user"; name: string; about: string; byItself?: boolean }[] = [
  { key: "smartSummary", icon: "list", name: N_("Summaries and suggested replies"), about: N_("Summarize in a conversation; three short replies to start from.") },
  { key: "smartActions", icon: "check", name: N_("What do I need to do?"), about: N_("A list of what a conversation asks of you, with due days.") },
  { key: "smartWriting", icon: "edit", name: N_("Writing help"), about: N_("Draft a reply, rewrite or translate what you write, in the composer.") },
  { key: "smartTranslate", icon: "thread", name: N_("Translate messages"), about: N_("Translate a message you read into another language.") },
  { key: "smartSearch", icon: "search", name: N_("Search in plain words"), about: N_("A question like “the PDF Johan sent before Christmas” becomes a search.") },
  { key: "smartMeetingPrep", icon: "calendar", name: N_("Before this meeting"), about: N_("In an event's details: a few lines from your recent mail with its people about it, and the messages they come from.") },
  { key: "smartFilters", icon: "filter", name: N_("Filters in plain words"), about: N_("In Settings › Filters: describe a filter, see it as a rule and how much of your mail it would have matched, then add it.") },
  { key: "smartCatchUp", icon: "inbox", name: N_("Catch up"), about: N_("The newest unread messages in the Inbox, a line each, from a strip at the top of the list.") },
  { key: "smartEventHints", icon: "calendar", name: N_("Offer to add meetings to the calendar"), about: N_("A line under the sender when a message proposes a meeting or a time. The model reads the message when you open it; the day and time are worked out from its words, not by the model."), byItself: true },
  { key: "smartSignatures", icon: "user", name: N_("Offer new contact details from signatures"), about: N_("A line under the sender when someone in your contacts signs with a phone number, title or company their card doesn't have. Nothing changes until you press Update contact."), byItself: true },
];
/** Whether a smart feature can be used now: the smart features on, a model ready, and this feature not turned off. */
export function useSmartFeature(k: SmartFeature): boolean {
  const ready = useSmartReady();
  const [on] = usePref(k);
  return ready && on !== false;
}

// ------------------------------------------------------------------ jobs
export interface Running<R> { done: Promise<Job<R>>; cancel: () => void }

/**
 * Starts a job and follows it until it ends (smartJobs.ts); `onUpdate` hears each step (and the tokens written so
 * far). `cancel` stops it, even before the service has answered with its id.
 */
export function runJob<R>(body: { kind: JobKind; messageIds?: string[]; question?: string; accountId?: string; refresh?: boolean; [more: string]: unknown }, onUpdate: (j: Job<R>) => void): Running<R> {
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
