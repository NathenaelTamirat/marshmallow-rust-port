#!/usr/bin/env bash
# Run the ORIGINAL marshmallow test-suite (<root>/tests, verbatim copy) against the
# reference installation in .venv-ref (original marshmallow 4.4.0 sources).
#
#   difftest/run_original_suite_against_ref.sh            # against .venv-ref (original)
#   difftest/run_original_suite_against_ref.sh port       # same suite against .venv (the port)
#   difftest/run_original_suite_against_ref.sh ref -k Nested   # extra args go to pytest
#
# The junit XML and the full console log are written to difftest/logs/.
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
WHICH="${1:-ref}"
if [[ $# -gt 0 ]]; then shift; fi
case "$WHICH" in
  ref)  PY="$ROOT/.venv-ref/bin/python" ;;
  port) PY="$ROOT/.venv/bin/python" ;;
  *) echo "usage: $0 [ref|port] [pytest args...]" >&2; exit 2 ;;
esac
mkdir -p "$HERE/logs"
STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
LOG="$HERE/logs/original_suite_${WHICH}_${STAMP}.log"
XML="$HERE/logs/original_suite_${WHICH}_${STAMP}.xml"
cd "$ROOT"
{
  echo "# original test-suite against: $WHICH"
  echo "# python: $PY"
  echo "# date (UTC): $STAMP"
  "$PY" -c 'import sys, marshmallow; print("# python", sys.version.split()[0]); print("# marshmallow from", marshmallow.__file__)'
} | tee "$LOG"
set +e
"$PY" -m pytest tests -p no:cacheprovider -q --junitxml="$XML" "$@" 2>&1 | tee -a "$LOG"
RC=${PIPESTATUS[0]}
set -e
echo "# exit code: $RC" | tee -a "$LOG"
echo "# log: $LOG"
exit "$RC"
