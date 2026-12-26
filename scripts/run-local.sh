#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ! -x target/release/rustklap ]]; then
  cargo build --release
fi
target/release/rustklap serve --port 8787 --data rustklap-data
