#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The Verilated simulation's dynamic section names no libatomic (issues
# 2078 and 2096): the patch links it statically. The
# section is read first, so that a failing readelf fails the test; only
# its (NEEDED) entries are looked at; and at least one is required, so
# that an empty read does not pass.
set -euo pipefail
readelf="$1"
sim="$2"
dyn="$("$readelf" -d "$sim")"
needed="$(grep -F '(NEEDED)' <<<"$dyn" || true)"
if [ -z "$needed" ]; then
    echo "FAIL: no (NEEDED) entries read from $sim"
    exit 1
fi
echo "$needed"
if grep -q 'libatomic' <<<"$needed"; then
    echo "FAIL: $sim loads libatomic from the host"
    exit 1
fi
echo "PASS: no libatomic among the NEEDED of $sim"
