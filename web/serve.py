#!/usr/bin/env python3
"""Serve web/dist locally for the browser build.

    python3 web/serve.py [port] [--isolate]

Sends the wasm MIME type, which streaming compilation needs. With --isolate
it sends the cross origin isolation headers (COOP and COEP) as well, which
the single threaded build does not need and a threaded one would. They are
off by default because COEP stops the page from being framed by a host on
another origin, which is how a host embeds it.
"""
import http.server
import os
import sys


class Handler(http.server.SimpleHTTPRequestHandler):
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".wasm": "application/wasm",
        ".js": "text/javascript",
    }

    isolate = False

    def end_headers(self):
        if self.isolate:
            self.send_header("Cross-Origin-Opener-Policy", "same-origin")
            self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        self.send_header("Cache-Control", "no-store")
        super().end_headers()


if __name__ == "__main__":
    arguments = [a for a in sys.argv[1:] if not a.startswith("--")]
    Handler.isolate = "--isolate" in sys.argv
    port = int(arguments[0]) if arguments else 8765
    # By path rather than by changing into it, so a rebuild that replaces
    # dist/ is served without restarting.
    dist = os.path.join(os.path.dirname(os.path.abspath(__file__)), "dist")
    handler = lambda *args, **kwargs: Handler(*args, directory=dist, **kwargs)
    http.server.ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever()
