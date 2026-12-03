#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The prebuilt Verilator driver asks the host for the C library, the
# maths library and the loader, and for nothing else (issues 2078 and
# 2101): bazel_toolchains_verilator links the C++ runtime and libatomic
# into it since 0.1.1. A simulation that runs does not show it, since a
# host that has libatomic.so.1 and libstdc++.so.6 runs the older driver
# too; the dynamic section does. It is read first, so that a failing
# readelf fails the test; only its (NEEDED) entries are looked at; and
# at least one is required, so that an empty read does not pass.
#
# The test is as strong as this: the driver of the 5.046 release before
# verilator-5.046-1 fails it, and the module's next bump has to pass it.
set -euo pipefail
readelf="$1"
driver="$2"
dyn="$("$readelf" -d "$driver")"
# The tag is in the second column: an address, then (NEEDED).
needed="$(grep -E '^[[:space:]]*0x[0-9a-fA-F]+[[:space:]]+\(NEEDED\)[[:space:]]' <<<"$dyn" || true)"
if [ -z "$needed" ]; then
    echo "FAIL: no (NEEDED) entries read from $driver"
    exit 1
fi
echo "$needed"
extra="$(sed -n 's/.*Shared library: \[\(.*\)\]$/\1/p' <<<"$needed" |
    grep -v -x -E 'libc\.so\.6|libm\.so\.6|ld-linux-x86-64\.so\.2' || true)"
if [ -n "$extra" ]; then
    echo "FAIL: $driver also asks the host for:"
    echo "$extra"
    exit 1
fi
echo "PASS: $driver needs only libc.so.6, libm.so.6 and ld-linux-x86-64.so.2"
