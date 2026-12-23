#!/usr/bin/env bash
# Proves tests/ is a byte-identical copy of the original marshmallow test-suite.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ORIG="$ROOT/../marshmallow/tests"
cd "$ORIG" && find . -type f -not -path '*/__pycache__/*' | sort | xargs shasum -a 256 > /tmp/mm_orig_tests.sha
cd "$ROOT/tests" && find . -type f -not -path '*/__pycache__/*' | sort | xargs shasum -a 256 > /tmp/mm_port_tests.sha
if diff -u /tmp/mm_orig_tests.sha /tmp/mm_port_tests.sha; then
  echo "OK: tests/ identical to original ($(wc -l < /tmp/mm_port_tests.sha | tr -d ' ') files)"
else
  echo "FAIL: tests/ differs from original"; exit 1
fi
