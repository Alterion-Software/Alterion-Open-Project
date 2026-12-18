#!/usr/bin/env python3
"""Drive the browser build through every ribbon command, view and format.

    python3 web/qa.py [URL] [OUT_DIR]

URL defaults to http://127.0.0.1:8765/index.html?qa (web/serve.py). Needs a
Chromium (brave, chromium or google-chrome on PATH) and the websocket-client
module. Writes OUT_DIR/results.json and a screenshot of every command that
opened something, and prints a summary.

For each ribbon tab it starts from a fresh copy of the Residential
Construction template with one task selected, runs each command the tab drew
(through the test hooks in crates/aop-app/src/web.rs, as a click would),
waits, and records what came up: a dialog, a view, a status line, or a panic.
After a panic the page is reloaded and the run carries on. Then every export
format is written and every importable one read back.
"""
import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request

import websocket

URL = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8765/index.html?qa"
OUT = sys.argv[2] if len(sys.argv) > 2 else "qa-out"
PORT = 9339
TABS = os.environ.get("QA_TABS", "Task,Resource,Report,Project,View,Format,Help").split(",")
FORMATS = os.environ.get("QA_FORMATS", "1") == "1"
# Commands that leave the page or wait on a person forever, run separately.
SKIP = {
    "help-feedback",
}
EXPORTS = ["pdf", "html", "xlsx", "csv", "xml", "mpp", "mpt"]
IMPORTS = ["xlsx", "csv", "xml", "mpp", "mpt"]


def browser():
    for name in ("brave", "chromium", "google-chrome", "chromium-browser"):
        if shutil.which(name):
            return name
    raise SystemExit("no Chromium on PATH")


class Page:
    def __init__(self):
        self.profile = tempfile.mkdtemp()
        self.proc = subprocess.Popen(
            [browser(), "--headless=new", "--no-sandbox", f"--user-data-dir={self.profile}",
             "--no-first-run", "--use-angle=swiftshader", "--enable-unsafe-swiftshader",
             f"--remote-debugging-port={PORT}", "--window-size=1600,1000", "about:blank"],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        for _ in range(100):
            try:
                tabs = json.load(urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json"))
                page = [t for t in tabs if t["type"] == "page"][0]
                break
            except Exception:
                time.sleep(0.2)
        self.ws = websocket.create_connection(page["webSocketDebuggerUrl"], timeout=60)
        self.n = 0
        self.log = []
        for method in ("Runtime.enable", "Log.enable", "Page.enable"):
            self.call(method)

    def call(self, method, params=None):
        self.n += 1
        mine = self.n
        self.ws.send(json.dumps({"id": mine, "method": method, "params": params or {}}))
        while True:
            message = json.loads(self.ws.recv())
            self.note(message)
            if message.get("id") == mine:
                return message.get("result", {})

    def note(self, message):
        method = message.get("method")
        if method == "Runtime.consoleAPICalled":
            args = message["params"]["args"]
            text = " ".join(str(a.get("value", a.get("description", ""))) for a in args)
            if message["params"]["type"] in ("error", "warning") or "panicked" in text:
                self.log.append(f"console.{message['params']['type']}: {text[:400]}")
        elif method == "Runtime.exceptionThrown":
            d = message["params"]["exceptionDetails"]
            self.log.append("exception: " + (d.get("exception", {}).get("description") or d.get("text", ""))[:400])

    def pump(self, seconds):
        end = time.time() + seconds
        self.ws.settimeout(0.2)
        try:
            while time.time() < end:
                try:
                    self.note(json.loads(self.ws.recv()))
                except websocket.WebSocketTimeoutException:
                    pass
        finally:
            self.ws.settimeout(60)

    def js(self, expression):
        result = self.call("Runtime.evaluate", {
            "expression": expression, "awaitPromise": True, "returnByValue": True})
        if "exceptionDetails" in result:
            raise RuntimeError(result["exceptionDetails"].get("exception", {}).get("description", "error"))
        return result.get("result", {}).get("value")

    def key(self, key):
        for kind in ("keyDown", "keyUp"):
            self.call("Input.dispatchKeyEvent", {"type": kind, "key": key, "code": key,
                                                 "windowsVirtualKeyCode": 27 if key == "Escape" else 0})

    def click(self, x, y):
        for kind in ("mouseMoved", "mousePressed", "mouseReleased"):
            self.call("Input.dispatchMouseEvent", {"type": kind, "x": x, "y": y, "button": "left",
                                                   "buttons": 1 if kind == "mousePressed" else 0, "clickCount": 1})

    def shot(self, path):
        data = self.call("Page.captureScreenshot", {"format": "png"})["data"]
        open(path, "wb").write(base64.b64decode(data))

    def load(self):
        self.call("Page.navigate", {"url": URL})
        for _ in range(120):
            self.pump(0.5)
            try:
                if self.js("!!(window.aop && window.wasmQa)"):
                    break
            except Exception:
                pass
        self.js("window.__panic = null; aop.on('error', m => window.__panic = m); 1")
        self.pump(0.5)
        # The licence notice, on a fresh profile.
        self.click(1099, 753)
        self.pump(0.5)

    def close(self):
        self.proc.kill()
        shutil.rmtree(self.profile, ignore_errors=True)


def fresh(page):
    page.js("aop.newFromTemplate('construction')")
    page.pump(0.4)
    page.js("wasmQa.__qaSelect(new Uint32Array([2]))")


def state(page):
    return json.loads(page.js("wasmQa.__qaState()"))


def run(page, tab, command):
    page.js(f"wasmQa.__qaSetTab({json.dumps(tab)})")
    page.pump(0.4)
    ran = page.js(f"wasmQa.__qaRun({json.dumps(command)})")
    page.pump(0.6)
    return ran


def scenarios(page):
    rows = []

    def check(name, steps):
        page.log.clear()
        try:
            ok, note = steps()
        except Exception as error:
            ok, note = False, str(error)[:300]
        if page.js("window.__panic") is not None:
            ok, note = False, "panicked: " + str(page.js("window.__panic"))[:300]
            page.load()
        rows.append({"name": name, "outcome": "pass" if ok else "fail", "note": note, "console": list(page.log)})
        page.js("wasmQa.__qaClose()")

    def macro():
        fresh(page)
        # Record New Macro in the command sweep left a recording running,
        # and while one runs the menu offers Stop Recording in its place.
        run(page, "View", "view-macros:stop")
        if not run(page, "View", "view-macros:record"):
            return False, "Record New Macro not drawn"
        run(page, "Task", "task-milestone")
        run(page, "View", "view-macros:stop")
        stopped = state(page).get("status")
        page.js("wasmQa.__qaClose()")
        page.pump(0.4)
        names = [c for c in json.loads(page.js("wasmQa.__qaCommands()")) if c[0].startswith("view-macros:") and c[0][12:].isdigit()]
        if not names:
            return False, f"no macro to run after recording ({stopped})"
        ran = run(page, "View", names[0][0])
        after = state(page)
        return bool(ran) and not after.get("dialog"), f"{stopped}; {after.get('status')}"

    def windows():
        fresh(page)
        run(page, "View", "view-window:new")
        run(page, "View", "view-window:new")
        page.shot(os.path.join(OUT, "scenario-window-tabs.png"))
        run(page, "View", "view-window:arrange")
        page.shot(os.path.join(OUT, "scenario-window-arranged.png"))
        run(page, "View", "view-window:arrange")
        run(page, "View", "view-window:switch")
        run(page, "View", "view-window:hide")
        run(page, "View", "view-window:unhide")
        after = state(page)
        return "could not be opened" not in (after.get("status") or ""), after.get("status")

    def dictionary():
        size = page.js("wasmQa.__qaDictionary('en_GB')")
        return bool(size), f"{size} bytes, checksum matched"

    def compare():
        fresh(page)
        ran = run(page, "Report", "rep-compare")
        after = state(page)
        return bool(ran) and after.get("dialog") == "CompareProjects", f"dialog {after.get('dialog')}"

    check("macro record and run", macro)
    check("window tabs", windows)
    check("dictionary download", dictionary)
    check("compare projects dialog", compare)
    return rows


def main():
    os.makedirs(OUT, exist_ok=True)
    page = Page()
    page.load()
    results = {"commands": [], "formats": [], "started": time.strftime("%Y-%m-%d %H:%M")}

    def alive():
        try:
            return page.js("window.__panic") is None
        except Exception:
            return False

    for tab in TABS:
        fresh(page)
        if not page.js(f"wasmQa.__qaSetTab({json.dumps(tab)})"):
            results["commands"].append({"tab": tab, "id": "(tab)", "caption": tab, "outcome": "fail",
                                        "note": "the tab is not offered"})
            continue
        page.pump(0.6)
        commands = json.loads(page.js("wasmQa.__qaCommands()"))
        print(f"{tab}: {len(commands)} commands", flush=True)
        for command_id, caption, enabled in commands:
            row = {"tab": tab, "id": command_id, "caption": caption, "enabled": enabled}
            if not enabled or command_id in SKIP:
                row["outcome"] = "skipped" if command_id in SKIP else "disabled"
                results["commands"].append(row)
                continue
            fresh(page)
            page.js(f"wasmQa.__qaSetTab({json.dumps(tab)})")
            page.pump(0.3)
            page.log.clear()
            try:
                ran = page.js(f"wasmQa.__qaRun({json.dumps(command_id)})")
            except Exception as error:
                ran = False
                row["error"] = str(error)[:300]
            page.pump(0.8)
            if not alive():
                row["outcome"] = "fail"
                row["note"] = "panicked: " + str(page.js("window.__panic"))[:300]
                page.shot(os.path.join(OUT, f"{tab}-{command_id}.png"))
                page.load()
            else:
                after = state(page)
                row["after"] = after
                row["outcome"] = "pass" if ran else "fail"
                if not ran:
                    row["note"] = row.get("error", "not drawn when run")
                if after.get("dialog") or after.get("backstage"):
                    page.shot(os.path.join(OUT, f"{tab}-{command_id}.png"))
                page.key("Escape")
                page.pump(0.2)
                page.js("wasmQa.__qaClose()")
            row["console"] = list(page.log)
            results["commands"].append(row)
            print(f"  {row['outcome']:8} {command_id:28} {caption[:30]:30} "
                  f"{(row.get('after') or {}).get('dialog') or (row.get('after') or {}).get('view') or ''}"[:160],
                  flush=True)

    # Formats: export each, then read each importable one back in.
    fresh(page)
    for extension in EXPORTS if FORMATS else []:
        row = {"format": extension, "direction": "export"}
        page.log.clear()
        try:
            path = page.js(f"wasmQa.__qaExport('qa.{extension}')")
            page.pump(1.5)
            size = page.js(f"wasmQa.__qaRead({json.dumps(path)}).length")
            after = state(page)
            row.update(outcome="pass" if size and not after.get("dialog") else "fail",
                       bytes=size, dialog=after.get("dialog"), path=path)
        except Exception as error:
            row.update(outcome="fail", note=str(error)[:300])
        if not alive():
            row.update(outcome="fail", note="panicked: " + str(page.js("window.__panic"))[:300])
            page.load()
            fresh(page)
        row["console"] = list(page.log)
        results["formats"].append(row)
        print(f"  export {extension:5} {row['outcome']} {row.get('bytes')}", flush=True)
        page.js("wasmQa.__qaClose()")

    for extension in IMPORTS if FORMATS else []:
        row = {"format": extension, "direction": "import"}
        page.log.clear()
        try:
            page.js(f"(() => {{ const b = wasmQa.__qaRead('/home/web/Documents/qa.{extension}');"
                    f" aop.newFromTemplate('blank'); aop.openPlan('back.{extension}', b); return 1 }})()")
            page.pump(2.0)
            after = state(page)
            ok = after.get("tasks", 0) >= 30 and not after.get("dialog")
            row.update(outcome="pass" if ok else "fail", tasks=after.get("tasks"), dialog=after.get("dialog"),
                       status=after.get("status"))
        except Exception as error:
            row.update(outcome="fail", note=str(error)[:300])
        if not alive():
            row.update(outcome="fail", note="panicked: " + str(page.js("window.__panic"))[:300])
            page.load()
        row["console"] = list(page.log)
        results["formats"].append(row)
        print(f"  import {extension:5} {row['outcome']} {row.get('tasks')}", flush=True)
        page.js("wasmQa.__qaClose()")

    # Scenarios that take more than one command.
    results["scenarios"] = [] if os.environ.get("QA_SCENARIOS", "1") != "1" else scenarios(page)
    for row in results["scenarios"]:
        print(f"  scenario {row['name']:28} {row['outcome']} {row.get('note', '')}", flush=True)

    page.close()
    json.dump(results, open(os.path.join(OUT, "results.json"), "w"), indent=1)
    counts = {}
    for row in results["commands"] + results["formats"] + results["scenarios"]:
        counts[row["outcome"]] = counts.get(row["outcome"], 0) + 1
    print("summary:", counts)
    open(os.path.join(OUT, "QA.md"), "w").write(markdown(results, counts))


def markdown(results, counts):
    """The run as the tables web/QA.md keeps."""
    lines = [f"Run {results['started']}: " + ", ".join(f"{n} {k}" for k, n in sorted(counts.items())), ""]
    tab = None
    for row in results["commands"]:
        if row["tab"] != tab:
            tab = row["tab"]
            lines += ["", f"### {tab}", "", "| command | id | result | opened |", "|---|---|---|---|"]
        after = row.get("after") or {}
        opened = after.get("dialog") or after.get("backstage") or after.get("view") or ""
        note = row.get("note", "")
        lines.append(f"| {row['caption']} | `{row['id']}` | {row['outcome']} | {opened}{' ' + note if note else ''} |")
    if results["formats"]:
        lines += ["", "### Formats", "", "| format | direction | result | detail |", "|---|---|---|---|"]
        for row in results["formats"]:
            detail = f"{row['bytes']} bytes" if row.get("bytes") else f"{row.get('tasks')} tasks" if row.get("tasks") else row.get("note", "")
            lines.append(f"| {row['format']} | {row['direction']} | {row['outcome']} | {detail} |")
    if results.get("scenarios"):
        lines += ["", "### Scenarios", "", "| scenario | result | detail |", "|---|---|---|"]
        for row in results["scenarios"]:
            lines.append(f"| {row['name']} | {row['outcome']} | {row.get('note', '')} |")
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    main()
