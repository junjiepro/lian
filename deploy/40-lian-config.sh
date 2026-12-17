#!/bin/sh
# Runtime-only public configuration; no project URLs or keys are baked into the image.
set -eu
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec python3 "$SCRIPT_DIR/render-config.py"
