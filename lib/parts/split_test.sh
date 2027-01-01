#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Each test of a Rust test binary is in exactly one of the targets that
# run it, and no target's filter is empty.
# Usage: split_test.sh BINARY FILTERS.., where each FILTERS is one target's,
# with commas between them. One more target skips them all.
set -euo pipefail
export LC_ALL=C
bin=$1
shift

# The names of the tests that the binary runs with these arguments.
names() { "$bin" --list "$@" | sed -n 's/: test$//p'; }

all=$(names | sort)
[ -n "$all" ] || { echo "$bin lists no test"; exit 1; }
bad=0
skip=()
split=
for group in "$@"; do
  IFS=, read -ra filters <<< "$group"
  for f in "${filters[@]}"; do
    [ -n "$(names "$f")" ] || { echo "no test has $f in its name"; bad=1; }
    skip+=(--skip "$f")
  done
  split+=$(names "${filters[@]}")$'\n'
done
split+=$(names "${skip[@]}")
split=$(sort <<< "$split" | sed '/^$/d')
if [ "$split" != "$all" ]; then
  echo "in no target, or, indented, in more than one:"
  comm -3 <(echo "$all") <(echo "$split")
  bad=1
fi
[ $bad -eq 0 ] && echo "$(wc -l <<< "$all") tests, each in one target"
exit $bad
