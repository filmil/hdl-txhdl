#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The wrapped Verilator driver answers --version with LD_LIBRARY_PATH
# unset and with it set to a directory that has no libatomic, so it loads
# the libatomic.so.1 shipped beside it (issue 2078). On a host that has
# libatomic.so.1 this passes either way; the dynamic section test of the
# simulation is the one that fails there if a patch is lost.
set -euo pipefail
driver="$1"
fail=0
for path in "" "/nonexistent"; do
    if [ -z "$path" ]; then
        out="$(env -u LD_LIBRARY_PATH "$driver" --version 2>&1)" || { echo "FAIL (unset): $out"; fail=1; continue; }
    else
        out="$(LD_LIBRARY_PATH="$path" "$driver" --version 2>&1)" || { echo "FAIL ($path): $out"; fail=1; continue; }
    fi
    case "$out" in
        Verilator\ *) echo "ok (${path:-unset}): $out" ;;
        *) echo "FAIL (${path:-unset}): $out"; fail=1 ;;
    esac
done
exit "$fail"
