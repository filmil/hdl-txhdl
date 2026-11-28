#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The wrapped Verilator driver loads the libatomic.so.1 shipped beside it
# (issues 2078 and 2096), not the host's. That a --version
# answers is not enough: on a host that has libatomic.so.1 it answers
# with or without the shipped copy. So the test checks that
# lib/libatomic.so.1 is beside the driver, and reads the loader's own
# trace (LD_DEBUG=libs) for the file it initialized, with LD_LIBRARY_PATH
# unset and with it set to a directory that has no libatomic.
set -euo pipefail
driver="$1"
shipped="$(dirname -- "$driver")/lib/libatomic.so.1"
if [ ! -e "$shipped" ]; then
    echo "FAIL: no lib/libatomic.so.1 beside $driver: the libatomic tag attribute or the patch is lost"
    exit 1
fi
want="$(readlink -f -- "$shipped")"
fail=0
for path in "" "/nonexistent"; do
    label="${path:-unset}"
    if [ -z "$path" ]; then
        out="$(env -u LD_LIBRARY_PATH LD_DEBUG=libs "$driver" --version 2>&1)" || { echo "FAIL ($label): $out"; fail=1; continue; }
    else
        out="$(LD_LIBRARY_PATH="$path" LD_DEBUG=libs "$driver" --version 2>&1)" || { echo "FAIL ($label): $out"; fail=1; continue; }
    fi
    if ! grep -q '^Verilator ' <<<"$out"; then
        echo "FAIL ($label): no version in: $out"
        fail=1
        continue
    fi
    loaded="$(sed -n 's/.*calling init: \(.*\/libatomic\.so\.1\)$/\1/p' <<<"$out" | head -n 1)"
    if [ -z "$loaded" ]; then
        echo "FAIL ($label): the loader's trace names no libatomic.so.1 it initialized"
        fail=1
    elif [ "$(readlink -f -- "$loaded")" != "$want" ]; then
        echo "FAIL ($label): the loader took $loaded, not the shipped $shipped"
        fail=1
    else
        echo "ok ($label): $(grep '^Verilator ' <<<"$out"); libatomic.so.1 from $loaded"
    fi
done
exit "$fail"
