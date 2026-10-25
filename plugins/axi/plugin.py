"""The axi plugin: adds `cy axi`. The commands live in axi.py; see cylinder-plugin.toml."""

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import axi  # noqa: E402
from cylinder_plugin import Plugin  # noqa: E402

plugin = Plugin()


@plugin.command("axi")
def run(ctx, args):
    code, text = axi.run(args, ctx.config)
    return {"exit": code, "output": text}


plugin.serve()
