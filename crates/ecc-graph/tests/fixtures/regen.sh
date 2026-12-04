#!/bin/sh
set -e
cd "$(dirname "$0")"
rust-analyzer scip mini/ws --output mini-ws.scip
rust-analyzer scip mini/solo --output mini-solo.scip
