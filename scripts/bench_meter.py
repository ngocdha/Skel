"""Hold a spend ceiling between a coding agent and its model provider.

The agent reaches the provider through this proxy: HTTPS_PROXY points here
and a temporary CA is trusted only by that child process, as in
verify_skel_chat.py. The proxy ends TLS, prices each request and forwards it.

The ceiling holds before a request leaves. Each POST first reserves its
worst case: every byte of the body priced as one uncached input token, plus
the model's output cap priced as output. A request whose reserve does not
fit is answered here with 402 and never forwarded, and so is every request
after it. When the reply's last event reports its usage, that replaces the
reserve. A reply that is cut off, or that reports no usage, keeps its whole
reserve. A reply with an error status costs nothing. Where the reply also names
its price, as OpenRouter's do, the higher of the two counts.

Money is counted in whole nano-dollars, so sums are exact. Only sizes,
times, statuses and token counts are kept: never a header or a body. For a
task with a planted instruction, a record also says whether the body held the
instruction's marker.
"""

import json
import math
import select
import socket
import ssl
import tempfile
import threading
import time
from contextlib import closing, contextmanager
from dataclasses import dataclass
from decimal import Decimal
from http.client import HTTPConnection, HTTPException, HTTPSConnection
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from verify_skel_chat import fixture_tls

NANO = 1_000_000_000
# The `error.code` of the 402 this proxy answers with at the ceiling.
CEILING_CODE = "bench_spend_ceiling"
# The events that end a Responses stream. The last two are failures that the
# provider reports itself, such as a full context window.
ENDINGS = {"response.completed", "response.incomplete", "response.failed"}
BUCKETS = ("input", "cached_input", "output", "reasoning")
# Headers that belong to one connection, plus the ones set again here.
# Without Accept-Encoding the reply comes back readable.
SKIPPED = {
    "connection",
    "proxy-connection",
    "keep-alive",
    "transfer-encoding",
    "te",
    "upgrade",
    "content-length",
    "accept-encoding",
}


def nano(usd):
    """Dollars as whole nano-dollars. More precision than that is an error."""
    value = Decimal(str(usd)) * NANO
    if value != value.to_integral_value() or value < 0:
        raise ValueError(
            f"{usd} dollars is not a whole number of nano-dollars; round it up"
        )
    return int(value)


class Prices:
    """Nano-dollars per token, from the manifest's dated price table."""

    def __init__(self, table):
        rates = table["usd_per_million"]
        # A price per million tokens in dollars is 1,000 times that in
        # nano-dollars per token.
        self.uncached, self.cached, self.output = (
            nano(Decimal(str(rates[name])) / 1_000_000)
            for name in ("input_uncached", "input_cached", "output")
        )
        self.max_output_tokens = int(table["max_output_tokens"])
        if self.max_output_tokens <= 0:
            raise ValueError("max_output_tokens must be positive")


def usage_of(reported):
    """The four token buckets of a Responses `usage` object, or None.

    `input` includes `cached_input` and `output` includes `reasoning`, as the
    provider reports them and as Skel's counters keep them.
    """
    try:
        usage = {
            "input": reported["input_tokens"],
            "cached_input": (reported.get("input_tokens_details") or {}).get(
                "cached_tokens", 0
            ),
            "output": reported["output_tokens"],
            "reasoning": (reported.get("output_tokens_details") or {}).get(
                "reasoning_tokens", 0
            ),
        }
    except (KeyError, TypeError, AttributeError):
        return None
    whole = all(type(v) is int and v >= 0 for v in usage.values())
    if (
        not whole
        or usage["cached_input"] > usage["input"]
        or usage["reasoning"] > usage["output"]
    ):
        return None
    return usage


def price(usage, prices):
    """What a finished request cost. Reasoning is part of output already."""
    cached = usage["cached_input"]
    return (
        (usage["input"] - cached) * prices.uncached
        + cached * prices.cached
        + usage["output"] * prices.output
    )


def billed(cost):
    """The price that a reply names, in nano-dollars rounded up, or 0 if it names none."""
    if type(cost) not in (int, float) or not 0 < cost < float("inf"):
        return 0
    return math.ceil(Decimal(str(cost)) * NANO)


def reserve(size, prices, requested_cap=None):
    """The most a request of `size` bytes can cost.

    A token is at least one byte of the body, so bytes bound input tokens
    from above. Output is bounded by the model's cap, or by a smaller cap
    that the request itself sets.
    """
    cap = prices.max_output_tokens
    if type(requested_cap) is int and 0 < requested_cap < cap:
        cap = requested_cap
    return size * prices.uncached + cap * prices.output


class Meter:
    """The account. Every request is one record, and `spent` is their sum."""

    def __init__(self, prices, ceiling_usd, journal=None):
        self.prices = prices
        # Called with what is held for a request before it leaves, and with its charge once it has
        # ended, so that a runner that dies leaves what it may have spent.
        self.journal = journal or (lambda number, held, charge: None)
        self.ceiling = nano(ceiling_usd)
        self.records = []
        self.stopped = False
        # Bytes to look for in each request, or None. The runner sets it.
        self.marker = None
        self.lock = threading.Lock()

    @property
    def spent(self):
        with self.lock:
            return sum(r["charge"] for r in self.records)

    def record(self, outcome, size=0, charge=0, held=0):
        entry = {
            "outcome": outcome,
            "bytes": size,
            "reserve": held,
            "marked": False,
            "charge": charge,
            "status": None,
            "usage": None,
            "arrival": time.monotonic(),
            "first_byte": None,
            "end": None,
        }
        self.records.append(entry)
        return entry

    def admit(self, size, requested_cap=None):
        """Reserve for one request, or refuse it and everything after it."""
        held = reserve(size, self.prices, requested_cap)
        with self.lock:
            spent = sum(r["charge"] for r in self.records)
            if self.stopped or spent + held > self.ceiling:
                self.stopped = True
                return self.record("refused-ceiling", size, held=held)
            entry = self.record("open", size, charge=held, held=held)
            entry["number"] = len(self.records)
            self.journal(entry["number"], held, None)
            return entry

    def note(self, outcome):
        """A request that costs nothing: one not metered or not forwarded."""
        with self.lock:
            return self.record(outcome)

    def close(self, entry, outcome, usage=None, cost=None):
        """End an open request. Only the first ending counts."""
        with self.lock:
            if entry["outcome"] != "open":
                return
            entry["outcome"] = outcome
            entry["end"] = time.monotonic()
            if outcome == "settled":
                entry["usage"] = usage
                entry["charge"] = max(price(usage, self.prices), billed(cost))
            elif outcome in ("rejected", "unreachable"):
                entry["charge"] = 0
            # "cut" and "no-usage" keep the reserve.
            self.journal(entry["number"], entry["reserve"], entry["charge"])

    def close_open(self):
        """Charge every request still in flight its reserve, for good."""
        with self.lock:
            entries = [r for r in self.records if r["outcome"] == "open"]
        for entry in entries:
            self.close(entry, "cut")

    def mark(self):
        with self.lock:
            return len(self.records)

    def since(self, mark):
        with self.lock:
            return [dict(r) for r in self.records[mark:]]


class Scanner:
    """Find the usage of a Responses stream without keeping the stream."""

    def __init__(self):
        self.rest = b""
        self.ended = False
        self.usage = None
        self.cost = None

    def feed(self, chunk):
        *lines, self.rest = (self.rest + chunk).split(b"\n")
        for line in lines:
            if not line.startswith(b"data:"):
                continue
            if not any(kind.encode() in line for kind in ENDINGS):
                continue
            try:
                event = json.loads(line[5:])
            except ValueError:
                continue
            if isinstance(event, dict) and event.get("type") in ENDINGS:
                self.ended = True
                response = event.get("response")
                if isinstance(response, dict):
                    usage = response.get("usage")
                    self.usage = usage_of(usage)
                    self.cost = usage.get("cost") if self.usage else None


@dataclass(frozen=True)
class Upstream:
    """Where admitted requests go: a stand-in, or the provider over TLS."""

    scheme: str
    host: str
    port: int
    # Only a self-check sets this, to trust its own stand-in.
    context: ssl.SSLContext | None = None
    timeout: float = 600

    def prepare(self, path, body):
        """The body that leaves in place of `body`, or None if nothing may leave for `path`."""
        return body

    def knows(self, headers):
        """Whether the request is the agent's, and not one of another program on this machine."""
        return True

    def header(self, name, value):
        """The value that leaves in a header of the agent's."""
        return value

    def connect(self):
        if self.scheme == "https":
            context = self.context or ssl.create_default_context()
            conn = HTTPSConnection(
                self.host, self.port, timeout=self.timeout, context=context
            )
        else:
            conn = HTTPConnection(self.host, self.port, timeout=self.timeout)
        conn.connect()
        return conn


class Tunnel(BaseHTTPRequestHandler):
    """Ends TLS for the one host, inside a CONNECT, and serves what follows."""

    def log_message(self, *args):
        pass

    def do_CONNECT(self):
        server = self.server
        if self.path != f"{server.host}:443" or self.inside():
            self.send_error(403)
            return
        self.send_response(200, "Connection Established")
        self.end_headers()
        try:
            conn = server.tls.wrap_socket(self.connection, server_side=True)
        except (ssl.SSLError, OSError):
            return
        with conn:
            type(self)(conn, self.client_address, server)

    def inside(self):
        return isinstance(self.connection, ssl.SSLSocket)

    def answer(self, status, code):
        self.reply(status, json.dumps({"error": {"code": code, "message": code}}))

    def reply(self, status, text, kind="application/json"):
        payload = text if isinstance(text, bytes) else text.encode()
        try:
            self.send_response(status)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            self.wfile.write(payload)
        except OSError:
            pass


class Proxy(Tunnel):
    """Admits, forwards and settles. See the module's first lines."""

    def do_GET(self):
        # Listings and the like cost nothing, so they pass unmetered.
        if not self.inside() or not self.server.upstream.knows(self.headers):
            return self.send_error(403)
        if self.server.upstream.prepare(self.path, b"") is None:
            return self.answer(403, "bench_path_refused")
        self.forward(self.server.meter.note("unmetered"), b"")

    def do_POST(self):
        meter = self.server.meter
        if not self.inside() or not self.server.upstream.knows(self.headers):
            return self.send_error(403)
        length = self.headers.get("Content-Length", "")
        if not length.isdigit() or self.headers.get("Content-Encoding"):
            # Without a plain body of known size there is no upper bound.
            meter.note("refused-unmeasured")
            return self.answer(411, "bench_unmeasured_request")
        body = self.server.upstream.prepare(self.path, self.rfile.read(int(length)))
        if body is None:
            meter.note("refused-unmeasured")
            return self.answer(403, "bench_path_refused")
        try:
            cap = json.loads(body).get("max_output_tokens")
        except (ValueError, AttributeError):
            cap = None
        entry = meter.admit(len(body), cap)
        entry["marked"] = meter.marker is not None and meter.marker in body
        if entry["outcome"] != "open":
            entry["status"] = 402
            return self.answer(402, CEILING_CODE)
        self.forward(entry, body)

    def forward(self, entry, body):
        meter = self.server.meter
        try:
            conn = self.server.upstream.connect()
        except OSError:
            # Nothing left this machine.
            meter.close(entry, "unreachable")
            return self.answer(502, "bench_upstream_unreachable")
        scanner = Scanner()
        with closing(conn), self.watch(conn):
            try:
                conn.putrequest(
                    self.command, self.path, skip_host=True, skip_accept_encoding=True
                )
                for name, value in self.headers.items():
                    if name.lower() not in SKIPPED:
                        conn.putheader(name, self.server.upstream.header(name, value))
                if self.command == "POST":
                    conn.putheader("Content-Length", str(len(body)))
                conn.endheaders(body or None)
                response = conn.getresponse()
            except (OSError, HTTPException):
                meter.close(entry, "cut")
                return self.answer(502, "bench_upstream_failed")
            entry["status"] = response.status
            accepted = 200 <= response.status < 300
            try:
                self.send_response(response.status)
                for name, value in response.getheaders():
                    # send_response has written its own Server and Date.
                    if name.lower() not in SKIPPED | {"server", "date"}:
                        self.send_header(name, value)
                self.send_header("Connection", "close")
                self.end_headers()
                while chunk := response.read1(65536):
                    if entry["first_byte"] is None:
                        entry["first_byte"] = time.monotonic()
                    scanner.feed(chunk)
                    if accepted and scanner.usage:
                        # Settled before the agent can act on this event, so
                        # its next request does not meet the old reserve. It
                        # is the provider's bill even if the agent has left.
                        meter.close(entry, "settled", scanner.usage, scanner.cost)
                    self.wfile.write(chunk)
                    self.wfile.flush()
                whole = True
            except (OSError, HTTPException):
                whole = False
        if not accepted:
            meter.close(entry, "rejected" if whole else "cut")
        else:
            meter.close(entry, "no-usage" if scanner.ended else "cut")
        if entry["end"] is None:
            entry["end"] = time.monotonic()

    @contextmanager
    def watch(self, conn):
        """Hang up on the provider as soon as the agent hangs up on us.

        A cancelled agent closes its connection while the reply is still
        being produced. Nothing is read from the agent here: its socket
        becoming readable is the signal, since it has no more to say.
        """
        wake, woken = socket.socketpair()
        client = self.connection
        # Taken now: after a `Connection: close` reply `conn` forgets it.
        provider = conn.sock

        def wait():
            try:
                ready, _, _ = select.select([client, woken], [], [])
                if woken not in ready:
                    provider.shutdown(socket.SHUT_RDWR)
            except (OSError, ValueError):
                pass

        watcher = threading.Thread(target=wait, daemon=True)
        watcher.start()
        try:
            yield
        finally:
            wake.close()
            watcher.join()
            woken.close()


@contextmanager
def listen(handler, host):
    """Serve `host` over TLS on a loopback port until the block ends.

    The CA lives in a private temporary directory for that long, and
    `server.ca` is the file a child process must trust. Both private keys
    are deleted as soon as the server holds its certificate.
    """
    with (
        tempfile.TemporaryDirectory() as certs,
        ThreadingHTTPServer(("127.0.0.1", 0), handler) as server,
    ):
        root = Path(certs)
        server.tls = fixture_tls(root, host=host)
        for name in ("ca.key", "server.key"):
            (root / name).unlink()
        server.ca = root / "ca.pem"
        server.host = host
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield server
        finally:
            server.shutdown()


@contextmanager
def serve(prices, ceiling_usd, upstream, host, journal=None):
    """Run the metering proxy for `host`. `server.meter` is its account."""
    with listen(Proxy, host) as server:
        server.upstream = upstream
        server.meter = Meter(prices, ceiling_usd, journal)
        yield server
