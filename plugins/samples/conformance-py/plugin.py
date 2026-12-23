"""The conformance sample in Python. See cylinder-plugin.toml."""

import os
import sys
import threading

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from cylinder_plugin import Plugin, RpcError  # noqa: E402

plugin = Plugin()
S = "py"
NAME = "conformance-" + S


def code_of(fn):
    try:
        fn()
    except RpcError as e:
        return {"code": e.code}
    return {"code": None}


@plugin.service("greeter-" + S, "greet")
def greet(ctx, params):
    greeting = (ctx.config or {}).get("greeting") or "hello"
    return "%s, %s" % (greeting, params["name"])


@plugin.service("greeter-" + S, "remember")
def remember(ctx, params):
    return ctx.call("state", "put", {"key": params["key"], "value": params["value"]})


@plugin.service("greeter-" + S, "recall")
def recall(ctx, params):
    return ctx.call("state", "get", {"key": params["key"]})


@plugin.service("greeter-" + S, "forbidden")
def forbidden(ctx, params):
    return code_of(lambda: ctx.call("secrets", "read", {}))


@plugin.service("greeter-" + S, "ping")
def ping(ctx, params):
    return ctx.dispatch("sample/ping", {"from": NAME})


@plugin.service("greeter-" + S, "undeclared_dispatch")
def undeclared_dispatch(ctx, params):
    return code_of(lambda: ctx.dispatch("sample/secret", {}))


@plugin.service("greeter-" + S, "register")
def register(ctx, params):
    declared = code_of(lambda: ctx.register("listen", "sample/decide", "waterfall"))
    undeclared = code_of(lambda: ctx.register("listen", "other/event", "emit"))
    return {"declared": declared["code"], "undeclared": undeclared["code"]}


@plugin.service("greeter-" + S, "journal_effect")
def journal_effect(ctx, params):
    intent = ctx.call("journal", "intent", {
        "fiber": params["fiber"], "kind": NAME + ".cleanup",
        "label": "cleanup " + params["item"], "payload": {"item": params["item"]},
    })
    ctx.call("journal", "commit", {"intent": intent["intent"], "handle": {"item": params["item"]}})
    return intent


@plugin.service("greeter-" + S, "journal_undeclared")
def journal_undeclared(ctx, params):
    return code_of(lambda: ctx.call("journal", "intent", {
        "fiber": params["fiber"], "kind": NAME + ".other", "label": "x", "payload": {},
    }))


@plugin.service("greeter-" + S, "crash")
def crash(ctx, params):
    os._exit(3)


@plugin.service("greeter-" + S, "hang")
def hang(ctx, params):
    threading.Event().wait()


@plugin.service("greeter-" + S, "log")
def log(ctx, params):
    for i in range(params["lines"]):
        print("log line %d %s" % (i, "x" * 200), file=sys.stderr, flush=True)
    return "logged"


@plugin.on("sample/decide", "waterfall")
def decide(ctx, args, next):
    value = args["value"]
    if value == "short":
        return "short:" + S
    if value == "twice":
        next({"value": "twice"})
        return "twice:%s" % code_of(lambda: next.raw({"value": "again"}))["code"]
    return next({"value": value + "+" + S}) + "!" + S


@plugin.on("sample/approve", "serial")
def approve(ctx, args):
    return "approved-by-" + S if args["who"] == S else None


@plugin.on("sample/collect", "parallel")
def collect(ctx, args):
    ctx.call("state", "put", {"key": "shared/collect/" + S, "value": args["n"]})


@plugin.on("sample/notify", "emit")
def notify(ctx, args):
    ctx.call("state", "put", {"key": "shared/notified/" + S, "value": args["n"]})


@plugin.command("hello-" + S)
def hello(ctx, args):
    if args[:1] == ["fail"]:
        return {"exit": 5, "output": "failing"}
    return {"exit": 0, "output": "hello from %s: %s" % (NAME, " ".join(args))}


@plugin.guard
def review(ctx, request):
    names = [c["capability"] for c in request["capabilities"]]
    if any("crash" in n for n in names):
        os._exit(3)
    if any("hang" in n for n in names):
        threading.Event().wait()
    if any("flood" in n for n in names):
        while True:
            os.write(1, b"x" * 65536)
    levels = {n: "deny" for n in names if "forbidden" in n}
    if not levels:
        return None
    return {"levels": levels, "max_ttl_ms": 600000, "reason": "refused by " + S}


@plugin.provider("sample-" + S)
def issue(ctx, params):
    if "crash" in params["capability"]:
        os._exit(3)
    return {
        "variables": {"SAMPLE_TOKEN": "tok-" + params["capability"]},
        "handle": {"token_ref": params["capability"], "run": params["run"]},
    }


@plugin.compensator(NAME + ".sample-" + S + ".revoke")
def revoke(ctx, params):
    ctx.call("state", "put", {
        "key": "shared/revoked/%s/%d" % (S, params["effect_id"]),
        "value": {"payload": params["payload"], "handle": params["handle"]},
    })


@plugin.compensator(NAME + ".cleanup")
def cleanup(ctx, params):
    ctx.call("state", "put", {"key": "shared/cleaned/%s/%s" % (S, params["payload"]["item"]), "value": True})


plugin.serve()
