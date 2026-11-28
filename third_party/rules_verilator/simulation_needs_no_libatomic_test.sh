#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The Verilated simulation's dynamic section names no libatomic (issue
# 2078): the patch links it statically. It also checks that the section
# was read, so that a failure to read it does not pass.
set -euo pipefail
readelf="$1"
sim="$2"
needed="$("$readelf" -d "$sim" | grep NEEDED || true)"
if [ -z "$needed" ]; then
    echo "FAIL: no NEEDED entries read from $sim"
    exit 1
fi
echo "$needed"
if grep -q "libatomic" <<<"$needed"; then
    echo "FAIL: $sim loads libatomic from the host"
    exit 1
fi
echo "PASS: no libatomic among the NEEDED of $sim"
