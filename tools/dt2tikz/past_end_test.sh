#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# Refuses a `--from` window that starts at or past the end of the trace
# (issue 2074).
set -euo pipefail

dt2tikz=$1
dt=$(mktemp)
trap 'rm -f "$dt"' EXIT

cat > "$dt" <<'EOF'
clk=0;a=0.
..
clk=1;a=1.
..
clk=0;a=0.
EOF

# Inside the trace: succeeds.
"$dt2tikz" "$dt" --from 2 > /dev/null

# At or past the end of the trace (4 ticks): must fail with a message.
for bad in 4 10; do
  if out=$("$dt2tikz" "$dt" --from "$bad" 2>&1); then
    echo "expected failure for --from $bad, got success" >&2
    exit 1
  fi
  echo "$out" | grep -q "past the end of the trace" || {
    echo "unexpected error for --from $bad: $out" >&2
    exit 1
  }
done
