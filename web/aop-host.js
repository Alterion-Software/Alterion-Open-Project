// The page's side of the browser build of Alterion Open Project.
//
//   import { boot } from "./aop-host.js";
//   const aop = await boot({
//     backend: "best",            // "best" (default) | "webgl" | "webgpu" | "auto"
//     planUrl: "/plans/a.aprj",   // optional: a plan to open once ready
//     onSave: ({ name, path, bytes }) => { ... },  // every file saved or exported
//     onError: (message) => { ... },  // the application stopped (a panic)
//     bridge: { origin: "https://host.example" },  // optional: see below
//   });
//   aop.openPlan("site.mpp", bytes);   // .aprj .mpp .xml .xlsx .csv ...
//   const bytes = aop.planBytes();     // the open plan, as .aprj
//   aop.planStatus();                  // { name, dirty }
//   aop.save();                        // Save, as the button does
//   aop.selectedTasks();               // the selected tasks, as stored in the plan
//   aop.templates();                   // [{ id, name, tasks }]
//   aop.newFromTemplate(id);           // a new plan from one of them
//   aop.setSession(token, { subject, name, email, picture, expiresIn, issuer });
//   aop.setSession(null);              // signed out here; the token is the page's
//
// Events, each with any number of listeners:
//   aop.on("save", ({ name, path, bytes }) => ...)
//   aop.on("selection", (tasks) => ...)   // the selection changed
//   aop.on("command", (id) => ...)        // a button on the page's tab
//   aop.on("error", (message) => ...)     // a panic; the page shows a reload notice
// onSave, onSelection, onCommand and onError are the same as on(...).
//
// The extension hook: one ribbon tab of the page's own, between View and Help.
//   aop.setRibbonTab({ label: "DuneSpan", groups: [
//     { label: "Sync", buttons: [{ id: "push", label: "Push", icon: "upload" }] },
//   ]});
//   aop.on("command", (id) => { ... });
//   aop.setRibbonTab(null);            // take the tab away again
//
// A file dropped on the page is opened as if it had been uploaded in Open.
// If the application panics it covers the page with a notice offering a
// reload, logs the message to the console and raises "error".
//
// The application draws into one canvas it adds to <body>, filling the page.
// To embed it in part of a larger page, load the page that boots it in an
// iframe; one application per page.
//
// The postMessage bridge, for a host on another origin that embeds it in an
// iframe. Boot with bridge: { origin } (index.html does this for
// ?origin=https://host.example). Only messages from that exact origin are
// read, and replies and events are posted to it alone.
//   host -> app  { aop: 1, id, method, args: [...] }
//   app -> host  { aop: 1, id, result }  or  { aop: 1, id, error }
//   app -> host  { aop: 1, event, detail }   ready, save, selection, command, error
// method is any API function above except on/onX. planBytes and the save
// event carry Uint8Array.
import init, * as wasm from "./aop.js";

const EVENTS = ["save", "selection", "command", "error"];

export async function boot(options = {}) {
  const started = performance.now();
  await init(options.wasmUrl);

  const listeners = Object.fromEntries(EVENTS.map((name) => [name, []]));
  const emit = (name, detail) => {
    for (const listener of listeners[name]) {
      try {
        listener(detail);
      } catch (error) {
        console.error(`[aop-host] a ${name} listener threw`, error);
      }
    }
  };
  const on = (name, listener) => {
    if (!listeners[name]) throw new Error(`no such event: ${name}`);
    listeners[name].push(listener);
    return () => {
      listeners[name] = listeners[name].filter((l) => l !== listener);
    };
  };
  wasm.onSave((detail) => emit("save", detail));
  wasm.onSelection((json) => emit("selection", JSON.parse(json)));
  wasm.onCommand((id) => emit("command", id));
  wasm.onError((message) => emit("error", message));
  if (options.onSave) on("save", options.onSave);
  if (options.onError) on("error", options.onError);

  const ready = new Promise((resolve) => wasm.onReady(resolve));
  const backend = await chooseBackend(options.backend || "best");
  wasm.start({ backend });
  await ready;
  console.log(`[aop-host] ready in ${Math.round(performance.now() - started)} ms on ${backend}`);

  const api = {
    openPlan: (name, bytes) =>
      wasm.openPlan(name, bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes)),
    planBytes: () => wasm.planBytes(),
    planStatus: () => wasm.planStatus(),
    save: () => wasm.save(),
    selectedTasks: () => JSON.parse(wasm.selectedTasks()),
    templates: () => JSON.parse(wasm.templates()),
    newFromTemplate: (id) => wasm.newFromTemplate(id),
    setRibbonTab: (spec) => wasm.setRibbonTab(spec),
    setSession: (token, profile) => wasm.setSession(token ?? undefined, profile ?? null),
    on,
    onSave: (listener) => on("save", listener),
    onSelection: (listener) => on("selection", listener),
    onCommand: (listener) => on("command", listener),
    onError: (listener) => on("error", listener),
    // Tests only: panic, to see the notice and the error event.
    __panicForTesting: () => wasm.__panicForTesting(),
  };

  if (options.bridge && options.bridge.origin) {
    bridge(api, options.bridge.origin, options.bridge.target || window.parent);
  }

  if (options.planUrl) {
    const response = await fetch(options.planUrl);
    if (!response.ok) throw new Error(`could not fetch ${options.planUrl}: ${response.status}`);
    const name = decodeURIComponent(
      new URL(options.planUrl, location.href).pathname.split("/").pop() || "plan.aprj",
    );
    api.openPlan(name, new Uint8Array(await response.arrayBuffer()));
  }
  window.aop = api;
  // The test hooks web/qa.py drives, only when asked for (index.html?qa).
  if (options.qa) window.wasmQa = wasm;
  return api;
}

const BRIDGED = [
  "openPlan", "planBytes", "planStatus", "save", "selectedTasks", "templates",
  "newFromTemplate", "setRibbonTab", "setSession",
];

// Answer a host page on `origin` through postMessage, and tell it about events.
function bridge(api, origin, target) {
  if (origin === "*") throw new Error("the bridge needs the host's exact origin, not *");
  const post = (message) => target.postMessage({ aop: 1, ...message }, origin);
  window.addEventListener("message", async (event) => {
    if (event.origin !== origin || event.source !== target) return;
    const message = event.data;
    if (!message || message.aop !== 1 || typeof message.method !== "string") return;
    const { id, method, args = [] } = message;
    try {
      if (!BRIDGED.includes(method)) throw new Error(`no such method: ${method}`);
      const result = await api[method](...args);
      post({ id, result });
    } catch (error) {
      post({ id, error: String(error && error.message ? error.message : error) });
    }
  });
  for (const name of EVENTS) api.on(name, (detail) => post({ event: name, detail }));
  post({ event: "ready" });
}

// Which renderer to ask for. "best" means WebGPU when this browser has a
// hardware adapter that hands out a device, and WebGL2 otherwise. A software
// adapter (SwiftShader, which headless browsers and machines without a
// usable GPU get) is passed over: there WebGPU lost its device after it was
// created, which gpui cannot fall back from, and the page stayed white. When
// WebGPU is asked for, gpui itself still falls back to WebGL2 if creating it
// fails. localStorage "aop/backend" pins a choice for this browser.
export async function chooseBackend(asked = "best") {
  const pinned = localStorage.getItem("aop/backend");
  if (asked === "best" && pinned) asked = pinned;
  if (asked !== "best") return asked;
  if (!navigator.gpu) return "webgl";
  try {
    const adapter = await navigator.gpu.requestAdapter({ powerPreference: "high-performance" });
    if (!adapter) return "webgl";
    const info = adapter.info || {};
    const described = `${info.vendor || ""} ${info.architecture || ""} ${info.description || ""}`;
    if (adapter.isFallbackAdapter || info.isFallbackAdapter || /swiftshader|llvmpipe|software/i.test(described)) {
      return "webgl";
    }
    const device = await adapter.requestDevice();
    device.destroy();
    return "auto";
  } catch (error) {
    return "webgl";
  }
}
