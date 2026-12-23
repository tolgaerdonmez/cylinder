#!/bin/sh
# Starts the guard with the python3 on PATH; `/usr/bin/env` does not exist everywhere.
exec python3 -I -B ./guard.py
