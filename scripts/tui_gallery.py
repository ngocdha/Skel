"""Draw the states of Skel's terminal interface on one page.

Builds the gallery example of skel-tui, which needs neither Skel nor a model,
and writes the page. With --watch it also serves the page on this machine and
draws it again whenever a source file of the interface is saved. The page in
the browser follows, marks what changed and shows a build that failed.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

WORKSPACE = Path(__file__).resolve().parents[1] / "codex-rs"
CRATE = WORKSPACE / "skel-tui"
# Its own, so that it never waits for another build in the checkout.
TARGET = WORKSPACE / "target" / "tui-gallery"
PAGE = TARGET / "index.html"
BUILD = re.compile(rb'data-build="([0-9a-f]+)"')
POLL = 0.2


def sources():
    """Return when each file the page is made of was last written."""
    paths = [CRATE / "Cargo.toml"]
    for folder in ("src", "examples"):
        paths += (CRATE / folder).rglob("*.*")
    times = {}
    for path in paths:
        try:
            times[path] = path.stat().st_mtime_ns
        except FileNotFoundError:
            # An editor may be replacing it.
            continue
    return times


def draw(page, offline):
    """Build the example and let it write the page. Return what went wrong."""
    command = ["cargo", "run", "--quiet", "--locked", "--profile", "dev-small"]
    command += ["-p", "skel-tui", "--features", "headless", "--example", "gallery"]
    if offline:
        command.append("--offline")
    # Written beside the page first, so that a browser never reads half of it.
    fresh = page.with_suffix(".new")
    done = subprocess.run(
        [*command, "--", str(fresh)],
        cwd=WORKSPACE,
        env={**os.environ, "CARGO_TARGET_DIR": str(TARGET)},
        stderr=subprocess.PIPE,
        text=True,
        errors="replace",
        check=False,
    )
    if done.returncode:
        return done.stderr.strip() or f"cargo ended with status {done.returncode}"
    os.replace(fresh, page)
    return None


class Gallery:
    """The page as it is now, and what broke since."""

    def __init__(self, page, offline):
        self.page = page
        self.offline = offline
        self.lock = threading.Lock()
        self.html = (
            b"<!DOCTYPE html><title>Skel</title>The first build has yet to work."
        )
        self.html += b'<meta http-equiv="refresh" content="1">'
        self.error = None

    def draw(self):
        start = time.monotonic()
        error = draw(self.page, self.offline)
        with self.lock:
            self.error = error
            if error is None:
                self.html = self.page.read_bytes()
        if error is None:
            print(f"drawn in {time.monotonic() - start:.1f} s", flush=True)
        else:
            print(error, file=sys.stderr, flush=True)

    def state(self):
        with self.lock:
            build = BUILD.search(self.html)
            return {"build": build and build[1].decode(), "error": self.error}

    def watch(self):
        drawn = None
        while True:
            # Read before the build, so that a file saved during it counts.
            found = sources()
            if found != drawn:
                self.draw()
                drawn = found
            time.sleep(POLL)


def handler(gallery):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/":
                with gallery.lock:
                    kind, body = "text/html; charset=utf-8", gallery.html
            elif self.path == "/state":
                kind, body = "application/json", json.dumps(gallery.state()).encode()
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            try:
                self.wfile.write(body)
            except ConnectionError:
                # The browser went on to something else.
                pass

        def log_message(self, *_):
            pass

    return Handler


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--watch", action="store_true", help="serve it and follow the sources"
    )
    parser.add_argument(
        "--port", type=int, default=8737, help="for --watch (default: 8737)"
    )
    parser.add_argument(
        "--output",
        type=Path,
        default=PAGE,
        help=f"the page (default: {PAGE.relative_to(WORKSPACE.parent)})",
    )
    parser.add_argument(
        "--offline", action="store_true", help="let Cargo download nothing"
    )
    args = parser.parse_args()

    page = args.output.resolve()
    page.parent.mkdir(parents=True, exist_ok=True)
    if not args.watch:
        error = draw(page, args.offline)
        if error is not None:
            sys.exit(error)
        print(page)
        return

    gallery = Gallery(page, args.offline)
    try:
        server = ThreadingHTTPServer(("127.0.0.1", args.port), handler(gallery))
    except OSError as error:
        sys.exit(f"port {args.port}: {error.strerror}. Name another one with --port.")
    print(f"http://127.0.0.1:{server.server_port}/", flush=True)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        gallery.watch()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
