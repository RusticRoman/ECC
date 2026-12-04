#!/bin/sh
sub="$1"
if [ "$sub" = "--list" ]; then
  echo "Installed Commands:"
  for name in $FAKE_CARGO_LIST; do echo "    $name"; done
  exit 0
fi
if [ "$sub" = "build" ]; then
  target="target"
  while [ $# -gt 0 ]; do
    if [ "$1" = "--target-dir" ]; then target="$2"; shift; fi
    shift
  done
  mkdir -p "$target/cargo-timings"
  cp "$FAKE_CARGO_DIR/timings.html" "$target/cargo-timings/cargo-timing.html"
fi
if [ -f "$FAKE_CARGO_DIR/$sub.out" ]; then cat "$FAKE_CARGO_DIR/$sub.out"; fi
var=$(printf %s "$sub" | tr - _)
eval "code=\${FAKE_CARGO_EXIT_$var:-0}"
exit "$code"
