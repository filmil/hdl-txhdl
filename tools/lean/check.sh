#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# lean_check's test (issue 2105): elaborates Lean files with the pinned
# Lean 4 release.
#
# A file given after --accept passes when Lean accepts all of it and
# prints nothing: an error, a declaration accepted only with `sorry`,
# and a warning, such as the linter's for a variable never used, each
# fail it. A file given as --reject MESSAGE FILE passes only when Lean
# fails on it and prints MESSAGE, so a Lean that cannot run at all does
# not pass it. A MESSAGE of several parts joined by " && " passes only
# when Lean prints every part, so that a planted copy can be required to
# fail by `decide` and on the statement named, rather than by an error
# that merely mentions it. Every file is tried and named, and the test fails when it
# is given no file to accept, so a list that expands to nothing fails.
#
# Usage: check.sh <lean> --accept FILE... [--reject MESSAGE FILE]...
set -u
# Nothing from outside decides what Lean reads: it finds its library
# beside itself.
unset LEAN_PATH LEAN_SYSROOT LEAN_SRC_PATH
lean=$1
shift
bad=0
accepted=0
run() {
  out=$("$lean" "$1" 2>&1)
  rc=$?
  [ -n "$out" ] && printf '%s\n' "$out"
}
# Whether Lean's output holds every part of a message, the parts
# joined by " && ".
all_in() {
  local rest=$1 part
  while :; do
    part=${rest%% && *}
    printf '%s' "$out" | grep -qiF -- "$part" || return 1
    [ "$part" = "$rest" ] && return 0
    rest=${rest#* && }
  done
}
mode=""
while [ $# -gt 0 ]; do
  case "$1" in
    --accept) mode=accept; shift; continue;;
    --reject)
      msg=$2
      src=$3
      shift 3
      run "$src"
      if [ "$rc" -eq 0 ] && ! printf '%s' "$out" | grep -q "warning:"; then
        echo "lean_check: $src elaborates, but it should be rejected"
        bad=1
      elif ! all_in "$msg"; then
        echo "lean_check: $src fails, but not with \"$msg\""
        bad=1
      else
        echo "lean_check: $src is rejected with \"$msg\", as it should be"
      fi
      continue;;
  esac
  if [ "$mode" != accept ]; then
    echo "lean_check: $1 given outside --accept"
    exit 2
  fi
  src=$1
  shift
  accepted=$((accepted + 1))
  run "$src"
  if [ "$rc" -ne 0 ]; then
    echo "lean_check: $src fails: Lean rejects it (exit $rc)"
    bad=1
  elif printf '%s' "$out" | grep -q "declaration uses 'sorry'"; then
    echo "lean_check: $src fails: it elaborates only with sorry"
    bad=1
  elif printf '%s' "$out" | grep -q "warning:"; then
    echo "lean_check: $src fails: Lean warns"
    bad=1
  else
    echo "lean_check: $src elaborates"
  fi
done
if [ "$accepted" -eq 0 ]; then
  echo "lean_check: no file to accept"
  bad=1
fi
exit "$bad"
