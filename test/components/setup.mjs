// Loaded with --import before each component test file: the .tsx loader, and a browser page (happy-dom) as the globals
// the UI expects (window, document, HTMLElement, localStorage…). Node's own globals stay where they exist (fetch, URL,
// timers…), except the ones a page has its own of, which the DOM's events and elements need to agree on.
import "./loader.mjs";
import { Window } from "happy-dom";

const window = new Window({ url: "http://localhost/", width: 1280, height: 800 });
// the DOM's own kinds of things win over Node's: an Event made by Node's class can't be dispatched on a happy-dom node
const PAGE_FIRST = new Set(["Event", "EventTarget", "CustomEvent", "MessageEvent", "AbortController", "AbortSignal", "DOMException",
  "Blob", "File", "FormData", "navigator", "location", "localStorage", "sessionStorage", "performance"]);
for (const key of Object.getOwnPropertyNames(window)) {
  if (key.startsWith("_") || key === "undefined" || key === "globalThis") continue;
  if (key in globalThis && !PAGE_FIRST.has(key)) continue;
  const desc = Object.getOwnPropertyDescriptor(window, key);
  if (!desc) continue;
  const value = typeof desc.value === "function" && !/^[A-Z]/.test(key) ? desc.value.bind(window) : undefined;
  Object.defineProperty(globalThis, key, value ? { ...desc, value } : { configurable: true, enumerable: desc.enumerable, get: () => window[key], set: (v) => { window[key] = v; } });
}
// getters on the window's prototype chain (document, navigator, location, localStorage…)
for (let proto = Object.getPrototypeOf(window); proto && proto !== Object.prototype; proto = Object.getPrototypeOf(proto)) {
  for (const key of Object.getOwnPropertyNames(proto)) {
    if (key === "constructor" || key.startsWith("_")) continue;
    if (key in globalThis && !PAGE_FIRST.has(key)) continue;
    const desc = Object.getOwnPropertyDescriptor(proto, key);
    if (!desc) continue;
    if (typeof desc.value === "function") Object.defineProperty(globalThis, key, { configurable: true, writable: true, value: desc.value.bind(window) });
    else Object.defineProperty(globalThis, key, { configurable: true, get: () => window[key], set: (v) => { window[key] = v; } });
  }
}
Object.defineProperty(globalThis, "window", { configurable: true, writable: true, value: window });
// React's act() warns unless told it runs in a test
globalThis.IS_REACT_ACT_ENVIRONMENT = true;
// No test reaches a server: requests go to the stand-in a test sets up (helpers.tsx mockApi, or its own XMLHttpRequest),
// and one it did not expect fails loudly instead of trying the network.
const noServer = (what) => { throw new Error(`${what} without a stand-in: component tests never reach a server`); };
globalThis.fetch = async (url) => noServer(`fetch ${url}`);
window.fetch = globalThis.fetch;
globalThis.XMLHttpRequest = class { open(m, url) { noServer(`XMLHttpRequest ${m} ${url}`); } };
