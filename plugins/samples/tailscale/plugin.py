"""One auth key of Tailscale per `cy run`. See cylinder-plugin.toml."""

import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from cylinder_plugin import Plugin  # noqa: E402

API = "https://api.tailscale.com"
TIMEOUT = 8  # seconds for one request; the host gives a whole call 30
LONGEST = 90 * 24 * 3600  # Tailscale's longest lifetime of a key, in seconds
CLOCKS = 300  # how far this clock and Tailscale's may be apart, in seconds

plugin = Plugin()


class Refused(Exception):
    """An answer that is no success. Its text holds nothing that was sent."""

    def __init__(self, what, status, body):
        try:
            says = json.loads(body)["message"]
        except (ValueError, KeyError, TypeError):
            says = "no reason given"
        super().__init__("Tailscale did not %s: %s (%d)" % (what, str(says)[:200], status))
        self.status = status


class StayHere(urllib.request.HTTPRedirectHandler):
    """Follows no redirect: it would take the credentials along."""

    def redirect_request(self, *args):
        return None


class Tailnet:
    """The keys of one tailnet, with an access token for this call only."""

    def __init__(self, ctx, secrets, tailnet=None):
        api = ctx.config.get("api") or API
        if not api.startswith(("https://", "http://127.0.0.1:")):
            raise ValueError("`api` must be an https address")
        self.client_id = ctx.config["client_id"]
        self.tailnet = tailnet or ctx.config.get("tailnet") or "-"
        self._api = api.rstrip("/") + "/api/v2"
        self._open = urllib.request.build_opener(StayHere).open
        self._token = None
        form = {
            "grant_type": "client_credentials",
            "client_id": self.client_id,
            "client_secret": secrets["oauth_client_secret"],
        }
        answer = self._send("accept the OAuth client", "POST", "/oauth/token",
                            urllib.parse.urlencode(form).encode())
        self._token = answer["access_token"]

    def _send(self, what, method, path, body=None, kind="application/x-www-form-urlencoded"):
        request = urllib.request.Request(self._api + path, data=body, method=method)
        if body is not None:
            request.add_header("Content-Type", kind)
        if self._token is not None:
            request.add_header("Authorization", "Bearer " + self._token)
        try:
            with self._open(request, timeout=TIMEOUT) as answer:
                text = answer.read(4 << 20)
        except urllib.error.HTTPError as e:
            raise Refused(what, e.code, e.read(64 << 10)) from None
        except OSError as e:
            raise RuntimeError("Tailscale did not answer: %s" % getattr(e, "reason", e)) from None
        return json.loads(text) if text.strip() else None

    def _keys(self, what, method, rest="", body=None):
        path = "/tailnet/%s/keys%s" % (urllib.parse.quote(self.tailnet, safe=""), rest)
        data = None if body is None else json.dumps(body).encode()
        return self._send(what, method, path, data, "application/json")

    def create(self, tag, description, seconds):
        device = {"reusable": False, "ephemeral": True, "preauthorized": True, "tags": ["tag:" + tag]}
        return self._keys("create a key", "POST", body={
            "description": description,
            "expirySeconds": seconds,
            "capabilities": {"devices": {"create": device}},
        })

    def described(self, description):
        """The ids of the keys with this description."""
        keys = self._keys("list its keys", "GET", "?all=true")["keys"]
        return [key["id"] for key in keys if key.get("description") == description]

    def delete(self, key_id):
        """Deletes a key; one that is not there any more is fine: a key that was used is gone."""
        try:
            self._keys("delete the key " + key_id, "DELETE", "/" + urllib.parse.quote(key_id, safe=""))
        except Refused as e:
            if e.status != 404:
                raise


def described_as(run):
    """What the key of a run is called at Tailscale: letters, digits, hyphens and spaces, 50 at most."""
    return ("cylinder run " + re.sub("[^A-Za-z0-9]", "-", run))[:50]


@plugin.provider("tailscale")
def issue(ctx, params):
    tag = params["capability"].partition(":")[2].rpartition("#")[0]
    if not re.fullmatch("[A-Za-z][A-Za-z0-9-]*", tag):
        raise ValueError("%r is no tag: letters, digits and hyphens, a letter first" % tag)
    now = int(time.time())
    seconds = min(max(params["expires_at"] // 1000 - now, 1), LONGEST)
    tailnet = Tailnet(ctx, params["secrets"])
    key = tailnet.create(tag, described_as(params["run"]), seconds)
    return {
        "variables": {"TS_AUTHKEY": key["key"]},
        "handle": {
            "key_id": key["id"],
            "tailnet": tailnet.tailnet,
            "client_id": tailnet.client_id,
            "expires": now + seconds,
        },
    }


@plugin.compensator("tailscale.tailscale.revoke")
def take_back(ctx, params):
    handle = params.get("handle")
    if handle is None:
        # `cy` died before the answer arrived. If there is a key, it is called after the run.
        tailnet = Tailnet(ctx, params["secrets"])
        for key_id in tailnet.described(described_as(params["payload"]["run"])):
            tailnet.delete(key_id)
        return
    if time.time() > handle["expires"] + CLOCKS:
        return  # it opens nothing any more
    if handle["client_id"] != ctx.config["client_id"]:
        # To another client "not found" says nothing about this key.
        raise ValueError("the key %s was made with the OAuth client %s, and the config now names another; "
                         "delete the key at Tailscale" % (handle["key_id"], handle["client_id"]))
    Tailnet(ctx, params["secrets"], handle["tailnet"]).delete(handle["key_id"])


plugin.serve()
