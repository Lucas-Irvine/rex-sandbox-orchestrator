#!/bin/sh
# Validate the templates without a subscription or network access.
set -eu
cd "$(dirname "$0")"
python3 -m unittest discover -s tests -p infra.py
