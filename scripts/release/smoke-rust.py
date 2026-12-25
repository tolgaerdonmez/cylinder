#!/usr/bin/env python3
"""Exercise the staged binaries and an axi archive over a loopback URL."""

from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tarfile
import tempfile
from threading import Thread


def smoke(cli, axi, probe):
    for binary in (cli / "cy", cli / "cy-priv", cli / "cy-hub", axi / "cy-axi"):
        if stat.S_IMODE(binary.stat().st_mode) != 0o755:
            raise SystemExit(f"Unexpected mode for {binary}")

    config = probe / "config"
    config.mkdir()
    (config / "cylinder.toml").touch()
    (config / "policy.toml").write_text(
        '[[rule]]\ncapability = "cylinder:plugins/axi#install"\nverdict = "auto"\n'
    )
    env = os.environ | {
        "CYLINDER_CONFIG_DIR": str(config),
        "CYLINDER_STATE_DIR": str(probe / "state"),
    }
    run = partial(subprocess.check_output, cwd=probe, env=env, text=True)
    cy = str(cli / "cy")
    doctor = json.loads(run([cy, "doctor", "--offline", "--json"]))
    if not doctor["healthy"] or doctor["config_error"] is not None:
        raise SystemExit(f"Unexpected offline doctor report: {doctor}")

    archive = f"{axi.name}.tar.gz"
    with tarfile.open(probe / archive, "w:gz") as output:
        output.add(axi, arcname=axi.name)
    handler = partial(SimpleHTTPRequestHandler, directory=probe)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        worker = Thread(target=server.serve_forever)
        worker.start()
        try:
            url = f"http://127.0.0.1:{server.server_port}/{archive}"
            print(run([cy, "plugin", "add", url, "--unsigned"]))
            if "usage: cy axi" not in run([cy, "axi", "--help"]):
                raise SystemExit("The installed axi command did not return its usage")
        finally:
            server.shutdown()
            worker.join()


if __name__ == "__main__":
    cli, axi = map(lambda value: Path(value).resolve(), sys.argv[1:])
    with tempfile.TemporaryDirectory() as directory:
        smoke(cli, axi, Path(directory))
