#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The Verilated simulation's dynamic section names no libatomic (issues
# 2078 and 2096): the patch links it statically. The
# section is read first, so that a failing readelf fails the test; only
# its (NEEDED) entries are looked at; and at least one is required, so
# that an empty read does not pass.
#
# The test is as strong as this: without the patch the simulation does
# need the library today. Remove the rules_verilator override in
# MODULE.bazel and it fails. Try that again when Verilator's runtime
# changes, since a simulation that came to need nothing from libatomic
# would pass with the patch or without it.
set -euo pipefail
readelf="$1"
sim="$2"
dyn="$("$readelf" -d "$sim")"
# The tag is in the second column: an address, then (NEEDED).
needed="$(grep -E '^[[:space:]]*0x[0-9a-fA-F]+[[:space:]]+\(NEEDED\)[[:space:]]' <<<"$dyn" || true)"
if [ -z "$needed" ]; then
    echo "FAIL: no (NEEDED) entries read from $sim"
    exit 1
fi
echo "$needed"
# The library by its file name: libatomic.so with its version, not a
# library whose name only begins like it.
if grep -E -q 'Shared library: \[libatomic\.so(\.[0-9]+)*\]' <<<"$needed"; then
    echo "FAIL: $sim loads libatomic from the host"
    exit 1
fi
echo "PASS: no libatomic among the NEEDED of $sim"
