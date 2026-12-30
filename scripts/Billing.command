#!/bin/sh
# Open the major clouds together from Finder. Pass other providers in a terminal.
set -eu
if [ "$#" -eq 0 ]; then set -- azure aws gcp; fi
exec "${HOME}/.local/bin/rbox" billing "$@" --check --open
