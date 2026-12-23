#!/usr/bin/env -S python3 -I -B
"""Refuses write access outside office hours, by this machine's clock."""

import json
import os
import sys
import time

config = json.loads(os.environ["CY_CONFIG"]) or {}
first, last = config.get("from", 7), config.get("to", 22)
request = json.load(sys.stdin)

reads = ("=read", "#read", "#view")
writes = [c["capability"] for c in request["capabilities"] if not c["capability"].endswith(reads)]
answer = {}  # no objection
if writes and not first <= time.localtime().tm_hour < last:
    answer["levels"] = {capability: "deny" for capability in writes}
    answer["reason"] = "no writes outside %02d:00-%02d:00" % (first, last)
json.dump(answer, sys.stdout)
