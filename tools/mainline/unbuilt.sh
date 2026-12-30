#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Whether the hourly run builds a commit, the tip of a mainline branch
# (issue 2295): it does until a run has given the commit a verdict.
#
#   unbuilt.sh COMMIT AGE RECORDS
#
# COMMIT is the full hash, AGE the commit's age in seconds, and RECORDS a
# checkout of the `ci-stats` branch, where each run of build.yml leaves
# run-<number>-<time>-<first 8 of the hash>.txt with the first line
#
#   run <number> on <hash> (<event>, <ref>): <status>
#
# Writes one line, which begins with `build` or `skip` and says why.
set -eu
commit=$1
age=$2
records=$3

case $commit in
  *[!0-9a-f]*) echo "not a hash: $commit" >&2; exit 2 ;;
esac
[ "${#commit}" -eq 40 ] || { echo "not a full hash: $commit" >&2; exit 2; }
# A clock that is behind the commit's makes the age negative.
case ${age#-} in
  '' | *[!0-9]*) echo "not a number of seconds: $age" >&2; exit 2 ;;
esac
# Without the records every commit would look new, each hour again.
[ -d "$records" ] || { echo "no records at $records" >&2; exit 2; }

short=$(printf %.8s "$commit")
for f in "$records"/run-*-"$short".txt; do
  [ -f "$f" ] || continue
  first=$(head -n 1 "$f")
  case $first in
    # A red commit is not built again each hour. A run that was cancelled,
    # or whose runner failed, leaves no record, and one that failed before
    # its checkout names no commit.
    "run "*" on $commit ("*"): success" | "run "*" on $commit ("*"): failure")
      echo "skip: $first"
      exit 0
      ;;
  esac
done

# A commit whose build never comes to a verdict, one that hangs for
# instance, would hold a runner hour after hour. After a day it is left
# to a run by hand.
if [ "$age" -ge 86400 ]; then
  echo "skip: no verdict, but the commit is over a day old"
else
  echo "build: no run has given it a verdict"
fi
