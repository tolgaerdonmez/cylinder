"""The cylinder plugin SDK for Python (standard library only).

Implement handlers, then call ``serve()``::

    from cylinder_plugin import Plugin

    plugin = Plugin()

    @plugin.service("greeter", "greet")
    def greet(ctx, params):
        return "hello, " + params["name"]

    plugin.serve()

Every incoming request runs on its own thread, so a handler may call back into the host
(``ctx.call``, ``next(...)``, ``ctx.dispatch``) while the host waits for it. One lock
serializes writes to stdout; logs go to stderr. Run plugins with ``python3 -I -B -u`` (no
bytecode written into the plugin tree, whose hash is pinned) and copy this
file and ``cylinder_plugin_protocol.py`` next to the plugin: a plugin tree is self-contained.
"""

import json
import os
import sys
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import cylinder_plugin_protocol as protocol  # noqa: E402

__all__ = ["Plugin", "RpcError", "Context", "Next", "protocol"]


class RpcError(Exception):
    """A JSON-RPC error: raise it from a handler, or catch it from a host call."""

    def __init__(self, code, message, data=None):
        super().__init__(message)
        self.code = code
        self.message = message
        self.data = data

    def to_json(self):
        out = {"code": self.code, "message": self.message}
        if self.data is not None:
            out["data"] = self.data
        return out


class _Conn:
    def __init__(self):
        self._lock = threading.Lock()
        self._next = 1
        self._pending = {}
        self.plugin = ""
        self.config = None

    def send(self, message):
        message["jsonrpc"] = "2.0"
        line = json.dumps(message, separators=(",", ":"))
        with self._lock:
            sys.stdout.write(line + "\n")
            sys.stdout.flush()

    def request(self, method, params):
        with self._lock:
            rid = self._next
            self._next += 1
            slot = {"done": threading.Event()}
            self._pending[rid] = slot
        self.send({"id": rid, "method": method, "params": params})
        slot["done"].wait()
        if "error" in slot:
            e = slot["error"]
            raise RpcError(e.get("code", protocol.INTERNAL_ERROR), e.get("message", ""), e.get("data"))
        return slot.get("result")

    def resolve(self, message):
        with self._lock:
            slot = self._pending.pop(message.get("id"), None)
        if slot is None:
            return
        if "error" in message:
            slot["error"] = message["error"]
        else:
            slot["result"] = message.get("result")
        slot["done"].set()


class Context:
    """A handler's view of the host."""

    def __init__(self, conn):
        self._conn = conn

    @property
    def plugin(self):
        return self._conn.plugin

    @property
    def config(self):
        return self._conn.config

    def call(self, service, method, params=None):
        """Calls a host service the manifest injects."""
        return self._conn.request(
            protocol.HOST_CALL, {"service": service, "method": method, "params": params}
        )

    def dispatch(self, event, args, default=None):
        """Dispatches an event the manifest lists under ``dispatch``."""
        params = {"event": event, "args": args}
        if default is not None:
            params["default"] = default
        return self._conn.request(protocol.EVENT_DISPATCH, params)

    def register(self, what, name, mode=None):
        """Asks the host to confirm a registration; refused unless the manifest declares it."""
        params = {"what": what, "name": name}
        if mode is not None:
            params["mode"] = mode
        return self._conn.request(protocol.REGISTER, params)

    def log(self, level, message):
        self._conn.send({"method": protocol.LOG, "params": {"level": level, "message": message}})


class Next:
    """The rest of a waterfall chain. Call it at most once; not calling it short-circuits."""

    def __init__(self, conn, token):
        self._conn = conn
        self._token = token
        self._used = False

    def __call__(self, args):
        if self._used:
            raise RpcError(protocol.NEXT_TOKEN, "next was already called")
        self._used = True
        return self.raw(args)

    def raw(self, args):
        """Invokes the token even if it was used (for tests of the host's refusal)."""
        return self._conn.request(protocol.NEXT_INVOKE, {"token": self._token, "args": args})


class Plugin:
    """A plugin under construction: register handlers with the decorators, then ``serve()``."""

    def __init__(self):
        self._services = {}
        self._listeners = {}
        self._commands = {}
        self._providers = {}
        self._compensators = {}
        self._guard = None
        self.protocol_version = protocol.PROTOCOL_VERSION

    def service(self, service, method):
        def wrap(fn):
            self._services[(service, method)] = fn
            return fn

        return wrap

    def on(self, event, mode):
        """Listens to ``event``; ``mode`` is emit, parallel, serial or waterfall."""

        def wrap(fn):
            self._listeners[event] = (mode, fn)
            return fn

        return wrap

    def command(self, name):
        def wrap(fn):
            self._commands[name] = fn
            return fn

        return wrap

    def provider(self, name):
        """Hands out access for one capability of a kind. ``params`` has ``capability``, ``run``,
        ``expires_at``, ``fiber["record"]`` (the grant, the job, the box) and ``secrets``. Returns a
        dict with the ``variables`` and ``files`` the manifest declares for the access and a
        ``handle`` for the take-back step: an id at the other system, never a credential. That step
        is the compensator of ``<plugin>.<name>.revoke``."""

        def wrap(fn):
            self._providers[name] = fn
            return fn

        return wrap

    def compensator(self, kind):
        def wrap(fn):
            self._compensators[kind] = fn
            return fn

        return wrap

    def guard(self, fn):
        """Judges every new request (the manifest needs a ``[guard]``). Returns a dict with any of
        ``levels`` (capability to word, strong or deny), ``max_ttl_ms`` and ``reason``; None or {}
        is no objection. It can only make the request stricter."""
        self._guard = fn
        return fn

    def _handle(self, ctx, conn, method, params):
        def missing(what):
            return RpcError(protocol.METHOD_NOT_FOUND, "no handler for " + what)

        if method == protocol.INITIALIZE:
            if self.protocol_version not in params.get("protocol_versions", []) and \
                    self.protocol_version == protocol.PROTOCOL_VERSION:
                raise RpcError(protocol.INVALID_PARAMS, "host does not offer " + self.protocol_version)
            conn.plugin = params.get("plugin", "")
            conn.config = params.get("config")
            return {"protocol_version": self.protocol_version}
        if method == protocol.SERVICE_CALL:
            fn = self._services.get((params["service"], params["method"]))
            if fn is None:
                raise missing(params["service"] + "." + params["method"])
            return fn(ctx, params.get("params"))
        if method in (protocol.EVENT_PARALLEL, protocol.EVENT_SERIAL, protocol.EVENT_WATERFALL):
            entry = self._listeners.get(params["event"])
            if entry is None:
                raise missing(params["event"])
            mode, fn = entry
            if mode == "waterfall":
                return fn(ctx, params["args"], Next(conn, params["next"]))
            out = fn(ctx, params["args"])
            return None if mode == "parallel" else out
        if method == protocol.COMMAND_RUN:
            fn = self._commands.get(params["command"])
            if fn is None:
                raise missing(params["command"])
            out = fn(ctx, params.get("args", []))
            if isinstance(out, str):
                return {"exit": 0, "output": out}
            return out
        if method == protocol.PROVIDER_ISSUE:
            fn = self._providers.get(params["provider"])
            if fn is None:
                raise missing(params["provider"])
            return fn(ctx, params)
        if method == protocol.COMPENSATE:
            fn = self._compensators.get(params["kind"])
            if fn is None:
                raise missing(params["kind"])
            fn(ctx, params)
            return None
        if method == protocol.GUARD_REVIEW:
            if self._guard is None:
                raise missing("the guard")
            return self._guard(ctx, params) or {}
        raise missing(method)

    def _run(self, conn, message):
        ctx = Context(conn)
        try:
            result = self._handle(ctx, conn, message["method"], message.get("params") or {})
            conn.send({"id": message["id"], "result": result})
        except RpcError as e:
            conn.send({"id": message["id"], "error": e.to_json()})
        except Exception as e:  # noqa: BLE001 - every handler failure becomes a structured error
            conn.send({"id": message["id"], "error": {"code": protocol.HANDLER_FAILED, "message": str(e)}})

    def _emit(self, conn, params):
        entry = self._listeners.get(params.get("event"))
        if entry is None:
            return
        try:
            entry[1](Context(conn), params.get("args"))
        except Exception as e:  # noqa: BLE001 - emit is fire-and-forget
            print("emit listener failed: %s" % e, file=sys.stderr, flush=True)

    def serve(self):
        """Serves the protocol on stdin and stdout until ``shutdown`` or end of input."""
        conn = _Conn()
        for line in sys.stdin:
            line = line.strip()
            if not line:
                continue
            try:
                message = json.loads(line)
            except ValueError as e:
                conn.send({"id": None, "error": {"code": protocol.PARSE_ERROR, "message": str(e)}})
                continue
            if "method" not in message:
                conn.resolve(message)
            elif message.get("id") is None:
                if message["method"] == protocol.EVENT_EMIT:
                    threading.Thread(target=self._emit, args=(conn, message.get("params") or {}), daemon=True).start()
            elif message["method"] == protocol.SHUTDOWN:
                conn.send({"id": message["id"], "result": None})
                sys.stdout.flush()
                os._exit(0)
            else:
                threading.Thread(target=self._run, args=(conn, message), daemon=True).start()
        sys.stdout.flush()
        os._exit(0)
