#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# lean_check's test (issue 2105): elaborates each Lean file with the
# pinned Lean 4 release. A file passes when Lean accepts all of it and
# prints nothing: an error, a declaration accepted only with `sorry`,
# and a warning, such as the linter's for a variable that is never
# used, each fail it. Every file is tried, and each is named.
# With `--reject`, the test passes only when every file fails, which is
# how the check is itself checked.
# Usage: check.sh [--reject] <lean> <file.lean>...
set -u
want=accept
if [ "${1:-}" = --reject ]; then
  want=reject
  shift
fi
lean=$1
shift
bad=0
for src in "$@"; do
  out=$("$lean" "$src" 2>&1)
  rc=$?
  [ -n "$out" ] && printf '%s\n' "$out"
  if [ "$rc" -ne 0 ]; then
    why="Lean rejects it (exit $rc)"
  elif printf '%s' "$out" | grep -q "declaration uses 'sorry'"; then
    why="it elaborates only with sorry"
  elif printf '%s' "$out" | grep -q "warning:"; then
    why="Lean warns"
  else
    why=""
  fi
  if [ "$want" = accept ] && [ -n "$why" ]; then
    echo "lean_check: $src fails: $why"
    bad=1
  elif [ "$want" = accept ]; then
    echo "lean_check: $src elaborates"
  elif [ -n "$why" ]; then
    echo "lean_check: $src is rejected, as it should be: $why"
  else
    echo "lean_check: $src elaborates, but it should be rejected"
    bad=1
  fi
done
exit "$bad"
