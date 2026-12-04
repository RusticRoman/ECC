#!/bin/sh
sleep "${FAKE_SLEEP:-0}"
out=""
while [ $# -gt 0 ]; do
  if [ "$1" = "--output" ]; then out="$2"; shift; fi
  shift
done
cp "$FAKE_SCIP_DIR/mini-$(basename "$PWD").scip" "$out"
exit "${FAKE_EXIT:-0}"
