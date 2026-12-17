#!/usr/bin/env python3
"""Serve web/dist locally for the browser build.

    python3 web/serve.py [port]

Sends the cross origin isolation headers (COOP and COEP) as well, which the
single threaded build does not need but a threaded one would, and the wasm
MIME type, which streaming compilation does need.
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

    def end_headers(self):
        self.send_header("Cross-Origin-Opener-Policy", "same-origin")
        self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
        self.send_header("Cache-Control", "no-store")
        super().end_headers()


if __name__ == "__main__":
    port = int(sys.argv[1]) if len(sys.argv) > 1 else 8765
    # By path rather than by changing into it, so a rebuild that replaces
    # dist/ is served without restarting.
    dist = os.path.join(os.path.dirname(os.path.abspath(__file__)), "dist")
    handler = lambda *args, **kwargs: Handler(*args, directory=dist, **kwargs)
    http.server.ThreadingHTTPServer(("127.0.0.1", port), handler).serve_forever()
