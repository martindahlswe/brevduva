// Shared by the component tests: the app's providers around a screen, and a stand-in for the server behind ui/src/api.ts.
import { afterEach } from "node:test";
import assert from "node:assert/strict";
import { act, cleanup, configure, render, type RenderResult } from "@testing-library/react";
import type { ReactNode } from "react";
import { DialogProvider, ToastProvider } from "../../ui/src/ui.tsx";
import { ContextMenuProvider } from "../../ui/src/ContextMenu.tsx";

/** One request the screen made: method, path after /api, and the JSON body (parsed). */
export interface Call { method: string; path: string; body: any }
/** What a route answers: a value (sent as JSON), or an error with its status. `undefined` answers 204. */
export type Answer = unknown | { status: number; error: string };
export type Routes = Record<string, Answer | ((call: Call) => Answer | Promise<Answer>)>;

const isError = (a: unknown): a is { status: number; error: string } => !!a && typeof a === "object" && "status" in a && "error" in a && Object.keys(a).length === 2;

/**
 * Replaces fetch: the screen talks to `routes` instead of a server. A route is "METHOD /path" (the path without /api and
 * without its query) or just "/path" for any method. Anything else answers 404, as the server would for a route it lacks.
 * Returns the requests made, in order.
 */
export function mockApi(routes: Routes = {}): Call[] {
  const calls: Call[] = [];
  globalThis.fetch = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = new URL(String(input), "http://localhost");
    const method = (init?.method ?? "GET").toUpperCase();
    const path = url.pathname.replace(/^\/api/, "") + url.search;
    const call: Call = { method, path, body: typeof init?.body === "string" ? JSON.parse(init.body) : init?.body };
    calls.push(call);
    const bare = url.pathname.replace(/^\/api/, "");
    const route = [`${method} ${path}`, `${method} ${bare}`, path, bare].find((k) => k in routes);
    if (route === undefined) return new Response(JSON.stringify({ error: "Not found" }), { status: 404, headers: { "content-type": "application/json" } });
    const r = routes[route];
    const answer = typeof r === "function" ? await (r as (c: Call) => Answer)(call) : r;
    if (isError(answer)) return new Response(JSON.stringify({ error: answer.error }), { status: answer.status, headers: { "content-type": "application/json" } });
    if (answer === undefined) return new Response(null, { status: 204 });
    return new Response(JSON.stringify(answer), { status: 200, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
  return calls;
}

/** The requests other than reads (what the screen changed on the server). */
export const writes = (calls: Call[]) => calls.filter((c) => c.method !== "GET");

const Providers = ({ children }: { children: ReactNode }) => <ToastProvider><DialogProvider><ContextMenuProvider>{children}</ContextMenuProvider></DialogProvider></ToastProvider>;
/** A screen as the app shows it: with toasts, dialogs and right-click menus (kept around it on rerender too). */
export const show = (ui: ReactNode): RenderResult => render(ui, { wrapper: Providers });

/** Lets React finish what an answer from the "server" started (its effects too) before the test goes on: in the app a
 *  person can't click that fast, but a test can, and an effect left over would then undo what the click did. */
export const settle = () => act(async () => {});

// waitFor and findBy… give up after 5 s, not 1: test files run side by side, and a busy machine is slow
configure({ asyncUtilTimeout: 5000 });

// every test starts on an empty page with nothing remembered
afterEach(() => { cleanup(); localStorage.clear(); });

/** Not on the page. (Not assert.equal(element, null): its message would diff a whole DOM element, which takes minutes.) */
export function absent(el: Element | null | undefined, message?: string) {
  if (el) assert.fail(message ?? `expected nothing, found <${el.tagName.toLowerCase()}> “${el.textContent?.slice(0, 80)}”`);
}
