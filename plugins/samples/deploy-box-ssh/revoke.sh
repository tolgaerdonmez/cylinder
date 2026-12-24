#!/bin/sh
# Closes a deploy session issue.sh opened (the take-back step of this kind).
# In: {"kind", "effect_id", "fiber", "roots", "version", "payload", "handle"} as JSON on stdin.
# Without a handle (the issue crashed before committing one), every session of the grant on the
# capability's host is closed.
set -eu
ssh="${CY_CONFIG_SSH:-ssh}"
input=$(cat)
host=$(printf '%s' "$input" | sed -n 's/.*"handle":{"host":"\([^"]*\)".*/\1/p')
session=$(printf '%s' "$input" | sed -n 's/.*"session":"\([^"]*\)".*/\1/p')
if [ -n "$host" ] && [ -n "$session" ]; then
  exec "$ssh" -o BatchMode=yes "$host" cy-deploy-session close "$session"
fi
host=$(printf '%s' "$input" | sed -n 's/.*"capability":"deploy-box:\([^#"]*\)#.*/\1/p')
[ -n "$host" ] || exit 0
exec "$ssh" -o BatchMode=yes "$host" cy-deploy-session close-all "$CY_FIBER"
