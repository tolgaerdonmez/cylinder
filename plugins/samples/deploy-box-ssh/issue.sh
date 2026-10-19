#!/bin/sh
# Issues `deploy-box:<host>#run`: opens a deploy session on the host.
# In: the request as JSON on stdin; CY_CAPABILITY, CY_FIBER and CY_CONFIG_SSH in the environment.
# Out: {"lease": ..., "handle": ...} on stdout. The resource grammar keeps <host> to
# [A-Za-z0-9._/-], so it is safe as an ssh destination.
set -eu
ssh="${CY_CONFIG_SSH:-ssh}"
host="${CY_CAPABILITY#deploy-box:}"
host="${host%%#*}"
raw=$("$ssh" -o BatchMode=yes "$host" cy-deploy-session open "$CY_FIBER")
session=$(printf '%s' "$raw" | tr -cd 'A-Za-z0-9._-')
if [ -z "$session" ]; then
  echo "$host returned no deploy session" >&2
  exit 1
fi
printf '{"lease":{"host":"%s","session":"%s"},"handle":{"host":"%s","session":"%s"}}\n' \
  "$host" "$session" "$host" "$session"
