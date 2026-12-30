#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Which commits the hourly run builds, by the records of the runs before
# it (issue 2295).
set -euo pipefail
unbuilt=$1
a=1111111122222222333333334444444455555555
# The same first eight, and another commit.
b=1111111199999999999999999999999999999999
bad=0

# expect WORD NAME AGE [RECORD]..: the answer for commit `a`, with these
# first lines as the records.
expect() {
  local want=$1 name=$2 age=$3 dir got n=0 line
  shift 3
  dir=$(mktemp -d -p "$TEST_TMPDIR")
  for line in "$@"; do
    n=$((n + 1))
    [[ -n "$line" ]] && line+=$'\n'"runner: any"$'\n'
    printf %s "$line" > "$dir/run-$n-20261229T000000-${a:0:8}.txt"
  done
  got=$(sh "$unbuilt" "$a" "$age" "$dir")
  echo "$name: $got"
  [[ "$got" == "$want: "* ]] || { echo "RED: $name, not $want" >&2; bad=1; }
}

expect build "a commit without a record" 60
# The run that is due an hour after the merge begins late, or is missed.
expect build "a commit older than an hour" 7500
expect skip "a green commit" 60 "run 7 on $a (schedule, main): success"
expect skip "a red commit" 60 "run 7 on $a (schedule, main): failure"
expect skip "a commit that a push built" 60 "run 7 on $a (push, main): success"
expect build "a cancelled run" 60 "run 7 on $a (schedule, main): cancelled"
expect skip "a cancelled run and a green one" 60 \
  "run 7 on $a (schedule, main): cancelled" \
  "run 8 on $a (schedule, main): success"
expect skip "a green run and a cancelled one" 60 \
  "run 7 on $a (schedule, main): success" \
  "run 8 on $a (workflow_dispatch, main): cancelled"
expect build "the same first eight, another commit" 60 \
  "run 7 on $b (schedule, main): success"
# The checkout failed. The file's name does not count.
expect build "a run that failed before its checkout" 60 \
  "run 7 on none (schedule, main): failure"
expect skip "a commit that is green on another branch" 60 \
  "run 7 on $a (schedule, dev): success"
expect build "an empty record" 60 ""
expect build "a verdict that is not in the first line" 60 \
  "run 7 on"$'\n'"run 7 on $a (schedule, main): success"
expect build "a clock behind the commit's" -30
expect build "a run of another workflow" 60 \
  "vivado run 7 on $a (schedule, main): success"
expect build "a minute under a day" 86340
expect skip "a day without a verdict" 86400
expect skip "an old commit that is green" 900000 \
  "run 7 on $a (schedule, main): success"

# Refused, and not taken for a commit without a record.
refused() {
  local rc=0 got
  got=$(sh "$unbuilt" "$@" 2> /dev/null) || rc=$?
  if [[ $rc -ne 2 || -n "$got" ]]; then
    echo "RED: not refused: $*" >&2
    bad=1
  fi
}
refused "$a" 60 "$TEST_TMPDIR/none"
refused "${a:0:8}" 60 "$TEST_TMPDIR"
refused "${a:0:39}g" 60 "$TEST_TMPDIR"
refused "$a" soon "$TEST_TMPDIR"
refused "$a" "" "$TEST_TMPDIR"
exit "$bad"
