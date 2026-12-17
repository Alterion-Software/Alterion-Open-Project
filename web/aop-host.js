// The page's side of the browser build of Alterion Open Project.
//
//   import { boot } from "./aop-host.js";
//   const aop = await boot({
//     backend: "webgl",           // "webgl" (default) | "webgpu" | "auto"
//     planUrl: "/plans/a.aprj",   // optional: a plan to open once ready
//     onSave: ({ name, path, bytes }) => { ... },  // every file saved or exported
//     onError: (message) => { ... },  // the application stopped (a panic)
//   });
//   aop.openPlan("site.mpp", bytes);   // .aprj .mpp .xml .xlsx .csv ...
//   const bytes = aop.planBytes();     // the open plan, as .aprj
//   aop.planStatus();                  // { name, dirty }
//   aop.save();                        // Save, as the button does
//   aop.selectedTasks();               // the selected tasks, as stored in the plan
//   aop.templates();                   // [{ id, name, tasks }]
//   aop.newFromTemplate(id);           // a new plan from one of them
//
// The extension hook: one ribbon tab of the page's own, between View and Help.
//   aop.setRibbonTab({ label: "DuneSpan", groups: [
//     { label: "Sync", buttons: [{ id: "push", label: "Push", icon: "upload" }] },
//   ]});
//   aop.onCommand((id) => { ... });    // a button on that tab was pressed
//   aop.setRibbonTab(null);            // take the tab away again
//
// A file dropped on the page is opened as if it had been uploaded in Open.
// If the application panics it covers the page with a notice offering a
// reload, logs the message to the console and calls onError with it.
//
// The application draws into one canvas it adds to <body>, filling the page.
// To embed it in part of a larger page, load the page that boots it in an
// iframe; one application per page.
import init, * as wasm from "./aop.js";

export async function boot(options = {}) {
  const started = performance.now();
  await init(options.wasmUrl);
  const ready = new Promise((resolve) => wasm.onReady(resolve));
  if (options.onSave) wasm.onSave(options.onSave);
  if (options.onError) wasm.onError(options.onError);
  // WebGL2 by default: WebGPU lost its device in headless testing, so it is
  // opt in ("webgpu" or "auto") until it is checked on real hardware.
  wasm.start({ backend: options.backend || "webgl" });
  await ready;
  console.log(`[aop-host] ready in ${Math.round(performance.now() - started)} ms`);

  const api = {
    openPlan: (name, bytes) =>
      wasm.openPlan(name, bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes)),
    planBytes: () => wasm.planBytes(),
    planStatus: () => wasm.planStatus(),
    save: () => wasm.save(),
    onSave: (callback) => wasm.onSave(callback),
    onError: (callback) => wasm.onError(callback),
    // Tests only: panic, to see the notice and onError.
    __panicForTesting: () => wasm.__panicForTesting(),
    selectedTasks: () => JSON.parse(wasm.selectedTasks()),
    templates: () => JSON.parse(wasm.templates()),
    newFromTemplate: (id) => wasm.newFromTemplate(id),
    setRibbonTab: (spec) => wasm.setRibbonTab(spec),
    onCommand: (callback) => wasm.onCommand(callback),
  };

  if (options.planUrl) {
    const response = await fetch(options.planUrl);
    if (!response.ok) throw new Error(`could not fetch ${options.planUrl}: ${response.status}`);
    const name = decodeURIComponent(
      new URL(options.planUrl, location.href).pathname.split("/").pop() || "plan.aprj",
    );
    api.openPlan(name, new Uint8Array(await response.arrayBuffer()));
  }
  window.aop = api;
  return api;
}
