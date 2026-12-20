#!/bin/sh
# `serve` (the default) migrates, then serves. Anything else runs as a hantera command,
# e.g. `schedule:work` for the scheduler container or `hantera:invite …` by hand.
set -e
if [ "${1:-serve}" = "serve" ]; then
  hantera migrate --force
  exec hantera serve --host "${SERVER_HOST:-0.0.0.0}" --port "${SERVER_PORT:-5150}"
fi
exec hantera "$@"
