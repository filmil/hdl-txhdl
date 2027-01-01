#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The program itself refuses a cut (issue 2385), as the build runs it: with the
# boxes as they are it ends well, and with logic in one, or with one of them
# left out, it fails and says so.
#
#   cut_check_test.sh COUNTER CIRCUIT SUM_BOX MORE_BOX
set -euo pipefail
counter=$1 circuit=$2 sum=$3 more=$4

"$counter" cut-check "$circuit" "sum=$sum" "more=$more"

# Has to end with 1 and with the words $1.
refused() {
  local words=$1 status=0
  shift
  "$counter" cut-check "$circuit" "$@" 2> "$TEST_TMPDIR/said" || status=$?
  cat "$TEST_TMPDIR/said"
  if [[ $status != 1 ]] || ! grep -qF "$words" "$TEST_TMPDIR/said"; then
    echo "FAILED: status $status, and wanted 1 with: $words" >&2
    exit 1
  fi
}

sed 's/\.word(word)/.word(~word)/' "$more" > "$TEST_TMPDIR/logic.v"
refused 'the box of `more` has to join ports' \
  "sum=$sum" "more=$TEST_TMPDIR/logic.v"
refused 'the circuit has the black box `more_box`' "sum=$sum"
