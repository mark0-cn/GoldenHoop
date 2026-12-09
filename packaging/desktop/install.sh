#!/bin/sh
set -eu
umask 077
exec /usr/bin/python3 -IB "$(dirname -- "$0")/desktopctl.py" install "$@"
